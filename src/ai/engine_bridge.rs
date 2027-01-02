use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ai::pricing::normalize_model_name;
use crate::contracts::{
    floor_hour, local_day_int, AiEventRecord, AiTimestampKind, AiUsageGranularity,
    AI_SOURCE_LOCAL_TOOL, AI_TIER_NONE, AI_TIER_REPORTED,
};

pub const SCAN_HELPER_FLAG: &str = "--ai-scan-helper";
const STREAM_BATCH_SIZE: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HelperEvent {
    client: String,
    provider: String,
    model_raw: String,
    model_norm: String,
    session_id: String,
    ts_ms: i64,
    duration_ms: Option<i64>,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    cache_write_1h: i64,
    reasoning: i64,
    message_count: i32,
    dedup_key: Option<String>,
    service_tier: Option<String>,
    cost: f64,
    cost_reported: bool,
    aggregate_hint: bool,
}

/// Entry point invoked from `src/main.rs` before single-instance / GUI initialization.
/// Returns `true` if the current process ran as the headless local scanner helper.
pub fn maybe_run_scan_helper_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some(SCAN_HELPER_FLAG) {
        return false;
    }

    let mut data_dir: Option<PathBuf> = None;
    let mut since: Option<String> = None;
    let mut disabled: Vec<String> = Vec::new();
    let mut use_cache = true;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                if let Some(v) = args.get(i + 1) {
                    data_dir = Some(PathBuf::from(v));
                    i += 2;
                    continue;
                }
            }
            "--since" => {
                if let Some(v) = args.get(i + 1) {
                    since = Some(v.clone());
                    i += 2;
                    continue;
                }
            }
            "--disabled" => {
                if let Some(v) = args.get(i + 1) {
                    disabled = v
                        .split(',')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect();
                    i += 2;
                    continue;
                }
            }
            "--no-cache" => {
                use_cache = false;
            }
            _ => {}
        }
        i += 1;
    }

    let exit_code = match run_helper_impl(data_dir, since, &disabled, use_cache) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            1
        }
    };
    std::process::exit(exit_code);
}

fn run_helper_impl(
    data_dir: Option<PathBuf>,
    since: Option<String>,
    disabled: &[String],
    use_cache: bool,
) -> Result<(), String> {
    tm_core::network::go_offline();
    if let Some(dir) = data_dir {
        let engine_dir = dir.join("ai_engine");
        let _ = std::fs::create_dir_all(&engine_dir);
        let _ = tm_core::paths::set_app_data_dir(engine_dir);
    }

    let clients: Vec<String> = tm_core::ClientId::iter()
        .filter(|c| c.parse_local())
        .map(|c| c.as_str().to_string())
        .filter(|id| !disabled.iter().any(|d| d == id))
        .collect();

    let mut opts = tm_core::LocalParseOptions::default();
    opts.use_env_roots = true;
    opts.clients = Some(clients);
    opts.since = since;

    let stdout = std::io::stdout();
    let mut writer = BufWriter::with_capacity(64 * 1024, stdout.lock());
    let mut write_err: Option<String> = None;

    tm_core::scan_local_unified_messages_sync(opts, use_cache, |m| {
        if write_err.is_some() {
            return;
        }
        let tokens = m.tokens.clamped_non_negative();
        if tokens.total() <= 0 {
            return;
        }
        let model_raw = m
            .pricing_model_id
            .as_deref()
            .unwrap_or(m.model_id.as_str())
            .to_string();
        let ev = HelperEvent {
            client: m.client.to_string(),
            provider: m.provider_id.to_string(),
            model_raw,
            model_norm: tm_core::canonical_model_id(m.model_id.as_str()),
            session_id: m.session_id.to_string(),
            ts_ms: m.timestamp,
            duration_ms: m.performance_duration_ms(),
            input: tokens.input,
            output: tokens.output,
            cache_read: tokens.cache_read,
            cache_write: tokens.cache_write,
            cache_write_1h: tokens.cache_write_1h,
            reasoning: tokens.reasoning,
            message_count: m.message_count,
            dedup_key: m.dedup_key,
            service_tier: m.service_tier.map(|s| s.to_string()),
            cost: m.cost,
            cost_reported: m.cost_source == tm_core::CostSource::ProviderReported
                && m.cost.is_finite()
                && m.cost >= 0.0,
            aggregate_hint: m.gemini_stats_aggregate || m.message_count > 1,
        };
        if let Ok(line) = serde_json::to_string(&ev) {
            if writer.write_all(line.as_bytes()).is_err() || writer.write_all(b"\n").is_err() {
                write_err = Some("子进程写出流中断".to_string());
            }
        }
    })?;

    if let Some(err) = write_err {
        return Err(err);
    }
    writer
        .flush()
        .map_err(|e| format!("刷新扫描子进程输出失败: {e}"))?;
    Ok(())
}

/// Runs `cicada --ai-scan-helper` as a short-lived child process so the OS reclaims
/// 100% of `tm-core` memory (~550–950 MB RSS) immediately after scanning finishes.
pub fn run_tm_core_subprocess<F>(
    data_dir: &Path,
    since_day_iso: Option<&str>,
    disabled_tools: &[String],
    cancel: &AtomicBool,
    mut on_batch: F,
) -> Result<usize, String>
where
    F: FnMut(&mut Vec<AiEventRecord>) -> Result<(), String>,
{
    let exe = std::env::current_exe().map_err(|e| format!("定位当前可执行文件失败: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg(SCAN_HELPER_FLAG)
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    if let Some(since) = since_day_iso {
        cmd.arg("--since").arg(since);
    }
    if !disabled_tools.is_empty() {
        cmd.arg("--disabled").arg(disabled_tools.join(","));
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 AI 扫描子进程失败: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取扫描子进程输出".to_string())?;

    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut line = String::new();
    let mut batch: Vec<AiEventRecord> = Vec::with_capacity(STREAM_BATCH_SIZE);
    let mut total = 0usize;
    let mut seq_index = 0usize;

    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("扫描已取消".to_string());
        }
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取扫描输出失败: {e}"))?;
        if bytes == 0 {
            break;
        }
        let Ok(raw) = serde_json::from_str::<HelperEvent>(line.trim()) else {
            continue;
        };
        let rec = helper_event_to_record(raw, seq_index);
        seq_index += 1;
        batch.push(rec);
        total += 1;
        if batch.len() >= STREAM_BATCH_SIZE {
            on_batch(&mut batch)?;
            batch.clear();
        }
    }

    if !batch.is_empty() {
        on_batch(&mut batch)?;
        batch.clear();
    }

    let status = child
        .wait()
        .map_err(|e| format!("等待扫描子进程退出失败: {e}"))?;
    if !status.success() {
        return Err(format!("扫描子进程异常退出 ({status})"));
    }
    Ok(total)
}

fn helper_event_to_record(raw: HelperEvent, fallback_seq: usize) -> AiEventRecord {
    // Convert tm-core milliseconds -> Cicada seconds (keep 0 for undated records).
    let ts = if raw.ts_ms > 0 {
        raw.ts_ms / 1000
    } else {
        0
    };
    let day = if ts > 0 { local_day_int(ts) } else { 0 };
    let hour_ts = if ts > 0 { floor_hour(ts) } else { 0 };

    let mut hasher = Sha256::new();
    hasher.update(AI_SOURCE_LOCAL_TOOL.as_bytes());
    hasher.update(b"|");
    hasher.update(raw.client.as_bytes());
    hasher.update(b"|");
    if let Some(ref dk) = raw.dedup_key.as_deref().filter(|s| !s.is_empty()) {
        hasher.update(b"dk:");
        hasher.update(dk.as_bytes());
    } else {
        hasher.update(
            format!(
                "pos:{}:{}:{}:{}:{}:{}:{}:{}",
                raw.session_id,
                raw.ts_ms,
                raw.model_raw,
                raw.input,
                raw.output,
                raw.cache_read,
                raw.cache_write,
                fallback_seq
            )
            .as_bytes(),
        );
    }
    let event_key: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let (cost_usd, pricing_tier) = if raw.cost_reported {
        (Some(raw.cost), AI_TIER_REPORTED.to_string())
    } else {
        (None, AI_TIER_NONE.to_string())
    };

    let usage_granularity = if raw.aggregate_hint {
        AiUsageGranularity::Aggregate
    } else if raw.message_count == 1 {
        AiUsageGranularity::Request
    } else {
        AiUsageGranularity::Unknown
    };
    let request_count = if raw.message_count > 0 {
        Some(raw.message_count as i64)
    } else {
        None
    };

    let mut known = vec!["input", "output"];
    if raw.cache_read > 0 {
        known.push("cache_read");
    }
    if raw.cache_write > 0 {
        known.push("cache_write");
    }
    if raw.reasoning > 0 {
        known.push("reasoning");
    }

    AiEventRecord {
        event_key,
        shared_request_key: None,
        token_fields_known: serde_json::to_string(&known).unwrap_or_else(|_| "[]".to_string()),
        ts,
        day,
        hour_ts,
        duration_ms: raw.duration_ms.filter(|&d| d >= 0),
        timestamp_kind: if ts > 0 {
            AiTimestampKind::Unknown
        } else {
            AiTimestampKind::Unknown
        },
        usage_granularity,
        source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
        source_label: display_client_label(&raw.client),
        source_id: raw.client,
        provider: raw.provider,
        model_raw: raw.model_raw,
        model_norm: raw.model_norm,
        service_tier: raw.service_tier.unwrap_or_default(),
        input_tokens: raw.input.max(0),
        output_tokens: raw.output.max(0),
        cache_read_tokens: raw.cache_read.max(0),
        cache_write_tokens: raw.cache_write.max(0),
        cache_write_1h_tokens: raw.cache_write_1h.clamp(0, raw.cache_write.max(0)),
        reasoning_tokens: raw.reasoning.max(0),
        request_count,
        raw_quota: None,
        cost_usd,
        pricing_version: None,
        pricing_tier,
        total_input_tokens: raw
            .input
            .max(0)
            .saturating_add(raw.cache_read.max(0))
            .saturating_add(raw.cache_write.max(0)),
        total_output_tokens: raw.output.max(0).saturating_add(raw.reasoning.max(0)),
    }
}

/// Independent lightweight read-only adapter for `~/.piwin/usage/usage.db`.
/// Uses `write_seq` cursor for fast incremental scans across 150K+ rows.
/// In Piwin's schema, `completion_tokens` includes `reasoning_tokens`.
pub fn scan_piwin_usage_db<F>(
    cursor_write_seq: i64,
    cutoff_ms: i64,
    cancel: &AtomicBool,
    mut on_batch: F,
) -> Result<(usize, i64), String>
where
    F: FnMut(&mut Vec<AiEventRecord>) -> Result<(), String>,
{
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok((0, cursor_write_seq));
    };
    let db_path = home.join(".piwin").join("usage").join("usage.db");
    if !db_path.is_file() {
        return Ok((0, cursor_write_seq));
    }

    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("只读打开 Piwin usage.db 失败: {e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));

    let mut stmt = conn
        .prepare(
            "SELECT step_uid, provider_id, model_requested, model_actual,
                    prompt_tokens, completion_tokens, cache_read_tokens, cache_write_tokens,
                    reasoning_tokens, duration_ms, cost_usd, cost_source,
                    source, recorded_at_ms, write_seq
             FROM usage_steps
             WHERE usage_missing = 0
               AND write_seq > ?1
               AND recorded_at_ms >= ?2
             ORDER BY write_seq ASC",
        )
        .map_err(|e| format!("准备查询 Piwin usage_steps 失败: {e}"))?;

    let mut rows = stmt
        .query(params![cursor_write_seq, cutoff_ms])
        .map_err(|e| format!("查询 Piwin usage_steps 失败: {e}"))?;

    let mut batch: Vec<AiEventRecord> = Vec::with_capacity(STREAM_BATCH_SIZE);
    let mut total = 0usize;
    let mut max_seq = cursor_write_seq;

    while let Some(r) = rows.next().map_err(|e| format!("读取 Piwin 记录失败: {e}"))? {
        if cancel.load(Ordering::Acquire) {
            return Err("扫描已取消".to_string());
        }
        let step_uid: String = r.get(0).unwrap_or_default();
        let provider: String = r.get::<_, Option<String>>(1).unwrap_or(None).unwrap_or_default();
        let model_req: String = r.get::<_, Option<String>>(2).unwrap_or(None).unwrap_or_default();
        let model_act: String = r.get::<_, Option<String>>(3).unwrap_or(None).unwrap_or_default();
        let prompt: i64 = r.get::<_, i64>(4).unwrap_or(0).max(0);
        let completion: i64 = r.get::<_, i64>(5).unwrap_or(0).max(0);
        let cache_read: i64 = r.get::<_, i64>(6).unwrap_or(0).max(0);
        let cache_write: i64 = r.get::<_, i64>(7).unwrap_or(0).max(0);
        let reasoning: i64 = r.get::<_, Option<i64>>(8).unwrap_or(None).unwrap_or(0).max(0);
        let duration_ms: Option<i64> = r.get::<_, Option<i64>>(9).unwrap_or(None).filter(|&d| d >= 0);
        let cost_usd_raw: Option<f64> = r.get::<_, Option<f64>>(10).unwrap_or(None);
        let cost_source: String = r.get::<_, Option<String>>(11).unwrap_or(None).unwrap_or_default();
        let source: String = r.get::<_, String>(12).unwrap_or_default();
        let recorded_at_ms: i64 = r.get::<_, i64>(13).unwrap_or(0);
        let write_seq: i64 = r.get::<_, i64>(14).unwrap_or(0);
        if write_seq > max_seq {
            max_seq = write_seq;
        }

        let model_raw = if !model_act.trim().is_empty() {
            model_act
        } else {
            model_req
        };
        if model_raw.trim().is_empty() || (prompt == 0 && completion == 0 && cache_read == 0 && cache_write == 0) {
            continue;
        }

        let model_norm = normalize_model_name(&model_raw);
        let ts = if recorded_at_ms > 0 {
            recorded_at_ms / 1000
        } else {
            0
        };
        let day = if ts > 0 { local_day_int(ts) } else { 0 };
        let hour_ts = if ts > 0 { floor_hour(ts) } else { 0 };

        // In Piwin, `completion_tokens` already includes `reasoning_tokens`.
        let output_text = completion.saturating_sub(reasoning);
        let total_output = completion.max(output_text.saturating_add(reasoning));

        let mut hasher = Sha256::new();
        hasher.update(b"local_tool|piwin|");
        hasher.update(step_uid.as_bytes());
        let event_key: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        // Only `cost_source == 'provider'` is authoritative L4.
        let (cost_usd, pricing_tier) = if cost_source.eq_ignore_ascii_case("provider") {
            match cost_usd_raw.filter(|v| v.is_finite() && *v >= 0.0) {
                Some(v) => (Some(v), AI_TIER_REPORTED.to_string()),
                None => (None, AI_TIER_NONE.to_string()),
            }
        } else {
            (None, AI_TIER_NONE.to_string())
        };

        let (usage_granularity, request_count) = match source.as_str() {
            "assistant-usage" | "compaction" => (AiUsageGranularity::Request, Some(1)),
            _ => (AiUsageGranularity::Unknown, None),
        };

        batch.push(AiEventRecord {
            event_key,
            shared_request_key: None,
            token_fields_known: "[\"input\",\"output\",\"cache_read\",\"cache_write\",\"reasoning\"]".to_string(),
            ts,
            day,
            hour_ts,
            duration_ms,
            timestamp_kind: AiTimestampKind::End,
            usage_granularity,
            source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
            source_id: "piwin".to_string(),
            source_label: "Piwin".to_string(),
            provider,
            model_raw,
            model_norm,
            service_tier: String::new(),
            input_tokens: prompt,
            output_tokens: output_text,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            cache_write_1h_tokens: 0,
            reasoning_tokens: reasoning,
            request_count,
            raw_quota: None,
            cost_usd,
            pricing_version: None,
            pricing_tier,
            total_input_tokens: prompt
                .saturating_add(cache_read)
                .saturating_add(cache_write),
            total_output_tokens: total_output,
        });
        total += 1;
        if batch.len() >= STREAM_BATCH_SIZE {
            on_batch(&mut batch)?;
            batch.clear();
        }
    }

    if !batch.is_empty() {
        on_batch(&mut batch)?;
        batch.clear();
    }
    Ok((total, max_seq))
}

fn display_client_label(id: &str) -> String {
    match id {
        "antigravity" | "antigravity-extension" | "antigravity-cli" => "Antigravity".to_string(),
        "claude" => "Claude Code".to_string(),
        "codex" => "Codex CLI".to_string(),
        "opencode" => "OpenCode".to_string(),
        "openclaw" => "OpenClaw".to_string(),
        "gemini" => "Gemini CLI".to_string(),
        "cursor" => "Cursor".to_string(),
        "pi" => "Pi".to_string(),
        "piwin" => "Piwin".to_string(),
        "cline" => "Cline".to_string(),
        "roocode" => "Roo Code".to_string(),
        "cherrystudio" => "Cherry Studio".to_string(),
        "workbuddy" => "WorkBuddy".to_string(),
        "devin-cli" => "Devin CLI".to_string(),
        "grok" => "Grok".to_string(),
        "zcode" => "ZCode".to_string(),
        other => other.to_string(),
    }
}
