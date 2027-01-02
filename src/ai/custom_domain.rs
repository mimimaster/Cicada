use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ai::pricing::{build_http_agent, normalize_model_name};
use crate::contracts::{
    floor_hour, local_day_int, now_unix_secs, AiEventRecord, AiSourceStatusRow, AiTimestampKind,
    AiUsageGranularity, CustomAiDomainConfig, CustomDomainAdapter, AI_HTTP_MAX_RETRIES,
    AI_HTTP_RETRY_BASE_MS, AI_SOURCE_CUSTOM_DOMAIN_API, AI_TIER_NONE, AI_TIER_REPORTED,
    NEWAPI_DEFAULT_PAGE_SIZE, NEWAPI_MAX_PAGES_PER_SYNC, NEWAPI_OVERLAP_SECS,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewApiCursor {
    pub committed_watermark: i64,
    pub range_start: i64,
    pub range_end: i64,
    pub resume_page: usize,
    pub account_scope: String,
    pub verified_quota_per_usd: Option<f64>,
    pub server_version: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DomainSyncResult {
    pub events: Vec<AiEventRecord>,
    pub state: AiSourceStatusRow,
    pub discovered_quota_per_usd: Option<f64>,
    pub server_version: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DomainTestResult {
    pub ok: bool,
    pub message: String,
    pub version: Option<String>,
    pub quota_per_usd: Option<f64>,
}

pub fn domain_source_id(domain_id: &str) -> String {
    format!("domain:{domain_id}")
}

/// Normalizes a domain or base URL; rejects wildcard patterns when building an HTTPS API endpoint.
pub fn resolve_api_base_url(cfg: &CustomAiDomainConfig) -> Result<String, String> {
    if let Some(raw) = cfg.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let trimmed = raw.trim_end_matches('/');
        let trimmed = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
        if !trimmed.starts_with("https://") {
            return Err("携带凭证的 API 站点必须使用 HTTPS".to_string());
        }
        return Ok(trimmed.to_string());
    }
    let dom = cfg.domain.trim().to_ascii_lowercase();
    if dom.is_empty() || dom.contains('*') {
        return Err("通配域名仅用于流量筛选；API 同步需填写具体 HTTPS 站点地址".to_string());
    }
    let host = dom.split(':').next().unwrap_or(&dom).trim_end_matches('/');
    if host.is_empty() {
        return Err("域名格式无效".to_string());
    }
    Ok(format!("https://{host}"))
}

fn account_scope_digest(base_url: &str, api_user_id: Option<&str>, token: &str) -> String {
    let mut h = Sha256::new();
    h.update(base_url.as_bytes());
    h.update(b"|");
    h.update(api_user_id.unwrap_or("").trim().as_bytes());
    h.update(b"|");
    h.update(token.trim().as_bytes());
    h.finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn test_newapi_connection(
    cfg: &CustomAiDomainConfig,
    token: &str,
    proxy_url: Option<&str>,
) -> DomainTestResult {
    let base = match resolve_api_base_url(cfg) {
        Ok(b) => b,
        Err(e) => {
            return DomainTestResult {
                ok: false,
                message: e,
                version: None,
                quota_per_usd: None,
            }
        }
    };
    let agent = build_http_agent(proxy_url);
    let (version, quota_per_usd) = fetch_api_status(&agent, &base).unwrap_or((None, None));
    if token.trim().is_empty() {
        return DomainTestResult {
            ok: false,
            message: "未配置访问令牌（需填写站点 System Access Token，而非 sk- Key）".to_string(),
            version,
            quota_per_usd,
        };
    }
    if token.trim().starts_with("sk-") {
        return DomainTestResult {
            ok: false,
            message: "检测到 sk- API Key，消费日志接口通常需要站点 System Access Token".to_string(),
            version,
            quota_per_usd,
        };
    }
    let url = format!("{base}/api/log/self?p=1&page_size=1&type=2");
    match get_authed_json(&agent, &url, token, cfg.api_user_id.as_deref()) {
        Ok(val) => {
            let success = val.get("success").and_then(|v| v.as_bool()).unwrap_or(false);
            if success {
                DomainTestResult {
                    ok: true,
                    message: match (&version, quota_per_usd) {
                        (Some(v), Some(q)) => format!("连接成功 · NewAPI {v} · quota_per_unit={q:.0}"),
                        (Some(v), None) => format!("连接成功 · NewAPI {v}"),
                        _ => "连接成功".to_string(),
                    },
                    version,
                    quota_per_usd,
                }
            } else {
                let msg = val
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("接口返回 success=false");
                DomainTestResult {
                    ok: false,
                    message: format!("接口校验失败: {msg}"),
                    version,
                    quota_per_usd,
                }
            }
        }
        Err(e) => DomainTestResult {
            ok: false,
            message: e,
            version,
            quota_per_usd,
        },
    }
}

pub fn sync_newapi_domain(
    cfg: &CustomAiDomainConfig,
    token: &str,
    existing_state: Option<&AiSourceStatusRow>,
    proxy_url: Option<&str>,
) -> Result<DomainSyncResult, String> {
    if cfg.adapter != CustomDomainAdapter::NewApiLog {
        return Err("当前域名未启用 NewAPI 日志适配器".to_string());
    }
    if token.trim().is_empty() {
        return Err("缺少站点访问令牌".to_string());
    }
    let base = resolve_api_base_url(cfg)?;
    let source_id = domain_source_id(&cfg.id);
    let now = now_unix_secs();
    let agent = build_http_agent(proxy_url);

    let (server_version, discovered_quota) = fetch_api_status(&agent, &base).unwrap_or((None, None));
    let effective_quota_per_usd = cfg
        .quota_per_usd
        .filter(|q| q.is_finite() && *q > 0.0)
        .or(discovered_quota);

    let scope = account_scope_digest(&base, cfg.api_user_id.as_deref(), token);
    let mut cursor: NewApiCursor = existing_state
        .and_then(|s| serde_json::from_str::<NewApiCursor>(&s.cursor_text).ok())
        .filter(|c| c.account_scope == scope)
        .unwrap_or_else(|| NewApiCursor {
            account_scope: scope.clone(),
            ..Default::default()
        });
    if cursor.verified_quota_per_usd.is_none() {
        cursor.verified_quota_per_usd = effective_quota_per_usd;
    }
    if server_version.is_some() {
        cursor.server_version = server_version.clone();
    }

    // Lock query boundaries for this sync round so pagination resumes cleanly.
    let (range_start, range_end, start_page) = if cursor.resume_page > 0 && cursor.range_end > 0 {
        (cursor.range_start, cursor.range_end, cursor.resume_page)
    } else {
        let start = cursor.committed_watermark.saturating_sub(NEWAPI_OVERLAP_SECS).max(0);
        (start, now, 1)
    };

    let mut events = Vec::new();
    let mut page = start_page;
    let mut completed = false;
    let mut pages_fetched = 0usize;
    let mut max_seen_ts = cursor.committed_watermark;

    while pages_fetched < NEWAPI_MAX_PAGES_PER_SYNC {
        let url = format!(
            "{base}/api/log/self?p={page}&page_size={NEWAPI_DEFAULT_PAGE_SIZE}&type=2&start_timestamp={range_start}&end_timestamp={range_end}"
        );
        let payload = get_authed_json(&agent, &url, token, cfg.api_user_id.as_deref())?;
        let (items, total_hint) = extract_log_items(&payload)?;
        let item_count = items.len();
        for item in &items {
            if let Some(ev) = parse_newapi_log_item(
                cfg,
                &source_id,
                &scope,
                item,
                effective_quota_per_usd,
            ) {
                if ev.ts > max_seen_ts {
                    max_seen_ts = ev.ts;
                }
                events.push(ev);
            }
        }
        pages_fetched += 1;
        if item_count < NEWAPI_DEFAULT_PAGE_SIZE {
            completed = true;
            break;
        }
        if let Some(total) = total_hint {
            if page * NEWAPI_DEFAULT_PAGE_SIZE >= total {
                completed = true;
                break;
            }
        }
        page += 1;
    }

    let (last_ok_ts, last_error) = if completed {
        cursor.committed_watermark = range_end.max(max_seen_ts);
        cursor.range_start = 0;
        cursor.range_end = 0;
        cursor.resume_page = 0;
        (now, None)
    } else {
        cursor.range_start = range_start;
        cursor.range_end = range_end;
        cursor.resume_page = page;
        (0, Some(format!("单次已拉取 {pages_fetched} 页，已保存断点待下次续拉")))
    };

    let prev_count = existing_state.map(|s| s.event_count).unwrap_or(0);
    let state = AiSourceStatusRow {
        source_id,
        source_kind: AI_SOURCE_CUSTOM_DOMAIN_API.to_string(),
        cursor_text: serde_json::to_string(&cursor).unwrap_or_default(),
        last_sync_ts: now,
        last_ok_ts,
        last_error,
        event_count: prev_count.saturating_add(events.len() as i64),
    };

    Ok(DomainSyncResult {
        events,
        state,
        discovered_quota_per_usd: discovered_quota,
        server_version,
    })
}

fn fetch_api_status(agent: &ureq::Agent, base_url: &str) -> Result<(Option<String>, Option<f64>), String> {
    let url = format!("{base_url}/api/status");
    let resp = agent
        .get(&url)
        .call()
        .map_err(|_| "请求 /api/status 失败".to_string())?;
    let val: serde_json::Value = resp
        .into_json()
        .map_err(|_| "解析 /api/status 响应失败".to_string())?;
    let data = val.get("data");
    let version = data
        .and_then(|d| d.get("version"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let quota = data
        .and_then(|d| d.get("quota_per_unit"))
        .and_then(|v| v.as_f64())
        .filter(|q| q.is_finite() && *q > 0.0);
    Ok((version, quota))
}

fn get_authed_json(
    agent: &ureq::Agent,
    url: &str,
    token: &str,
    api_user_id: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut last_err = String::new();
    for attempt in 0..AI_HTTP_MAX_RETRIES {
        let mut req = agent
            .get(url)
            .set("Authorization", &format!("Bearer {}", token.trim()));
        if let Some(uid) = api_user_id.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.set("New-Api-User", uid);
        }
        match req.call() {
            Ok(resp) => {
                return resp
                    .into_json::<serde_json::Value>()
                    .map_err(|_| "解析站点日志 JSON 失败".to_string());
            }
            Err(ureq::Error::Status(code, _)) => {
                // Never include token or full URL query string in errors.
                if code == 401 || code == 403 {
                    return Err(format!("站点鉴权失败 (HTTP {code})，请检查 System Access Token 或 New-Api-User"));
                }
                last_err = format!("站点接口返回 HTTP {code}");
                if code < 500 && code != 429 {
                    return Err(last_err);
                }
            }
            Err(ureq::Error::Transport(_)) => {
                last_err = "站点网络连接失败".to_string();
            }
        }
        if attempt + 1 < AI_HTTP_MAX_RETRIES {
            let delay = AI_HTTP_RETRY_BASE_MS.saturating_mul(1_u64 << attempt);
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    Err(last_err)
}

fn extract_log_items(val: &serde_json::Value) -> Result<(Vec<serde_json::Value>, Option<usize>), String> {
    if val.get("success").and_then(|v| v.as_bool()) == Some(false) {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误");
        return Err(format!("站点日志接口报错: {msg}"));
    }
    let Some(data) = val.get("data") else {
        return Err("站点日志响应缺少 data 字段".to_string());
    };
    if let Some(arr) = data.as_array() {
        return Ok((arr.clone(), None));
    }
    let total = data
        .get("total")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let arr = data
        .get("items")
        .or_else(|| data.get("logs"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| "站点日志格式暂不兼容（缺少 items 数组）".to_string())?;
    Ok((arr.clone(), total))
}

pub fn parse_newapi_log_item(
    cfg: &CustomAiDomainConfig,
    source_id: &str,
    account_scope: &str,
    item: &serde_json::Value,
    quota_per_usd: Option<f64>,
) -> Option<AiEventRecord> {
    // Only consume logs (type == 2) when the field is present.
    if let Some(t) = item.get("type").and_then(|v| v.as_i64()) {
        if t != 2 {
            return None;
        }
    }
    let raw_ts = item.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
    // Normalize milliseconds to seconds if server returns 13-digit epoch.
    let ts = if raw_ts > 10_000_000_000 {
        raw_ts / 1000
    } else {
        raw_ts
    };
    let day = if ts > 0 { local_day_int(ts) } else { 0 };
    let hour_ts = if ts > 0 { floor_hour(ts) } else { 0 };

    let model_raw = item
        .get("model_name")
        .or_else(|| item.get("model"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .trim()
        .to_string();
    let model_norm = normalize_model_name(&model_raw);

    let prompt_tokens = item
        .get("prompt_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let completion_tokens = item
        .get("completion_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let raw_quota = item.get("quota").and_then(|v| v.as_i64());

    let log_id = item
        .get("id")
        .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)));
    let req_id = item
        .get("request_id")
        .or_else(|| item.get("other").and_then(|o| o.get("request_id")))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);

    // Deterministic event key bound to domain + account scope + native log ID.
    let mut hasher = Sha256::new();
    hasher.update(AI_SOURCE_CUSTOM_DOMAIN_API.as_bytes());
    hasher.update(b"|");
    hasher.update(source_id.as_bytes());
    hasher.update(b"|");
    hasher.update(account_scope.as_bytes());
    hasher.update(b"|");
    if let Some(ref id) = log_id {
        hasher.update(b"id:");
        hasher.update(id.as_bytes());
    } else {
        hasher.update(format!("ts:{ts}:{model_raw}:{prompt_tokens}:{completion_tokens}:{raw_quota:?}").as_bytes());
    }
    let event_key: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    // Actual deduction uses verified `quota_per_usd` ONLY (never multiplied by `price_multiplier`).
    let (cost_usd, pricing_tier) = match (raw_quota, quota_per_usd) {
        (Some(q), Some(unit)) if unit.is_finite() && unit > 0.0 => {
            (Some((q as f64) / unit), AI_TIER_REPORTED.to_string())
        }
        _ => (None, AI_TIER_NONE.to_string()),
    };

    let duration_ms = item
        .get("use_time")
        .and_then(|v| v.as_i64())
        .filter(|&s| s > 0)
        .map(|s| s.saturating_mul(1000));

    let mut known = vec!["input", "output"];
    if item.get("cache_tokens").is_some() {
        known.push("cache_read");
    }
    let cache_read = item
        .get("cache_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let label = if cfg.label.trim().is_empty() {
        cfg.domain.clone()
    } else {
        cfg.label.clone()
    };

    Some(AiEventRecord {
        event_key,
        shared_request_key: req_id,
        token_fields_known: serde_json::to_string(&known).unwrap_or_else(|_| "[]".to_string()),
        ts,
        day,
        hour_ts,
        duration_ms,
        timestamp_kind: AiTimestampKind::End,
        usage_granularity: AiUsageGranularity::Request,
        source_kind: AI_SOURCE_CUSTOM_DOMAIN_API.to_string(),
        source_id: source_id.to_string(),
        source_label: label,
        provider: String::new(),
        model_raw,
        model_norm,
        service_tier: String::new(),
        input_tokens: prompt_tokens,
        output_tokens: completion_tokens,
        cache_read_tokens: cache_read,
        cache_write_tokens: 0,
        cache_write_1h_tokens: 0,
        reasoning_tokens: 0,
        request_count: Some(1),
        raw_quota,
        cost_usd,
        pricing_version: None,
        pricing_tier,
        total_input_tokens: prompt_tokens.saturating_add(cache_read),
        total_output_tokens: completion_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_https_and_rejects_wildcards() {
        let mut cfg = CustomAiDomainConfig {
            id: "d1".to_string(),
            domain: "*.example.com".to_string(),
            adapter: CustomDomainAdapter::NewApiLog,
            ..Default::default()
        };
        assert!(resolve_api_base_url(&cfg).is_err());

        cfg.base_url = Some("https://api.example.com/v1".to_string());
        assert_eq!(resolve_api_base_url(&cfg).unwrap(), "https://api.example.com");

        cfg.base_url = Some("http://api.example.com".to_string());
        assert!(resolve_api_base_url(&cfg).is_err());
    }

    #[test]
    fn parses_newapi_consume_log_and_skips_non_consume() {
        let cfg = CustomAiDomainConfig {
            id: "y".to_string(),
            domain: "api.yorickjue.com".to_string(),
            label: "Yorick Gateway".to_string(),
            adapter: CustomDomainAdapter::NewApiLog,
            price_multiplier: 0.5, // Must NOT alter actual quota deduction.
            ..Default::default()
        };
        let topup = serde_json::json!({
            "id": 1, "type": 1, "created_at": 1798800000, "quota": 500000
        });
        assert!(parse_newapi_log_item(&cfg, "domain:y", "s1", &topup, Some(500_000.0)).is_none());

        let consume = serde_json::json!({
            "id": 2, "type": 2, "created_at": 1798800010, "model_name": "gemini-helium",
            "prompt_tokens": 1200, "completion_tokens": 300, "quota": 250000, "use_time": 4
        });
        let ev = parse_newapi_log_item(&cfg, "domain:y", "s1", &consume, Some(500_000.0))
            .expect("consume row");
        assert_eq!(ev.cost_usd, Some(0.5));
        assert_eq!(ev.pricing_tier, AI_TIER_REPORTED);
        assert_eq!(ev.raw_quota, Some(250_000));
        assert_eq!(ev.duration_ms, Some(4000));

        // When quota_per_usd is unknown, keep raw_quota and cost_usd = None.
        let unverified = parse_newapi_log_item(&cfg, "domain:y", "s1", &consume, None).unwrap();
        assert_eq!(unverified.cost_usd, None);
        assert_eq!(unverified.raw_quota, Some(250_000));
    }
}
