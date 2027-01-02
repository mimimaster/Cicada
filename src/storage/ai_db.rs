use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::contracts::{
    day_int_days_ago, day_int_to_local_start_ts, floor_hour, local_day_int, local_day_start_ts,
    shift_day_int, weekday_mon0, AiEventRecord, AiGroupRow, AiHeatmapDay, AiLedgerSnapshot,
    AiPricingMetaRow, AiSourceStatusRow, AiTimePoint, AiTimeRange, AiTimestampKind, AiTotals,
    AiUsageGranularity, AI_EVENT_RETENTION_DAYS, AI_TIER_REPORTED,
};
use crate::storage::settings::{ensure_private_dir, set_private_file};

const AI_DB_FILE_NAME: &str = "ai_usage.db";

/// Standalone AI usage ledger database (`ai_usage.db`).
/// Physically isolated from `traffic.db` so `cicada-collector` and `cicada-ai-worker`
/// never contend on SQLite WAL write locks.
pub struct AiDb {
    conn: Connection,
    path: PathBuf,
}

impl AiDb {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        ensure_private_dir(data_dir)?;
        let path = data_dir.join(AI_DB_FILE_NAME);
        Self::open_path(&path)
    }

    pub fn open_path(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let conn = Connection::open(path).map_err(|e| format!("打开 AI 数据库失败: {e}"))?;
        set_private_file(path);
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("设置 AI 数据库超时失败: {e}"))?;

        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = OFF;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -1024;",
        )
        .map_err(|e| format!("初始化 AI 数据库 PRAGMA 失败: {e}"))?;

        Self::init_schema(&conn)?;
        set_private_file(path);
        for suffix in ["-wal", "-shm"] {
            let sidecar = PathBuf::from(format!("{}{}", path.display(), suffix));
            if sidecar.exists() {
                set_private_file(&sidecar);
            }
        }

        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    fn init_schema(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS ai_usage_events (
                event_key              TEXT NOT NULL PRIMARY KEY,
                shared_request_key     TEXT,
                token_fields_known     TEXT NOT NULL,
                ts                     INTEGER NOT NULL,
                day                    INTEGER NOT NULL,
                hour_ts                INTEGER NOT NULL,
                duration_ms            INTEGER,
                timestamp_kind         TEXT NOT NULL,
                usage_granularity      TEXT NOT NULL,
                source_kind            TEXT NOT NULL,
                source_id              TEXT NOT NULL,
                source_label           TEXT NOT NULL,
                provider               TEXT NOT NULL DEFAULT '',
                model_raw              TEXT NOT NULL,
                model_norm             TEXT NOT NULL,
                service_tier           TEXT NOT NULL DEFAULT '',
                input_tokens           INTEGER NOT NULL DEFAULT 0,
                output_tokens          INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens      INTEGER NOT NULL DEFAULT 0,
                cache_write_tokens     INTEGER NOT NULL DEFAULT 0,
                cache_write_1h_tokens  INTEGER NOT NULL DEFAULT 0,
                reasoning_tokens       INTEGER NOT NULL DEFAULT 0,
                request_count          INTEGER,
                raw_quota              INTEGER,
                cost_usd               REAL,
                pricing_version        TEXT,
                pricing_tier           TEXT NOT NULL DEFAULT 'none',
                total_input_tokens     INTEGER NOT NULL DEFAULT 0,
                total_output_tokens    INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_ai_events_day ON ai_usage_events (day, source_kind, source_id);
            CREATE INDEX IF NOT EXISTS idx_ai_events_hour ON ai_usage_events (hour_ts, model_norm);
            CREATE INDEX IF NOT EXISTS idx_ai_events_reconcile ON ai_usage_events (source_kind, request_count, ts);

            CREATE TABLE IF NOT EXISTS ai_usage_1h (
                hour_ts                INTEGER NOT NULL,
                day                    INTEGER NOT NULL,
                source_kind            TEXT NOT NULL,
                source_id              TEXT NOT NULL,
                model_norm             TEXT NOT NULL,
                provider               TEXT NOT NULL DEFAULT '',
                input_tokens           INTEGER NOT NULL DEFAULT 0,
                output_tokens          INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens      INTEGER NOT NULL DEFAULT 0,
                cache_write_tokens     INTEGER NOT NULL DEFAULT 0,
                cache_write_1h_tokens  INTEGER NOT NULL DEFAULT 0,
                reasoning_tokens       INTEGER NOT NULL DEFAULT 0,
                request_count          INTEGER,
                cost_usd               REAL,
                unpriced_count         INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (hour_ts, source_kind, source_id, model_norm, provider)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS idx_ai_1h_day ON ai_usage_1h (day);

            CREATE TABLE IF NOT EXISTS ai_source_state (
                source_id              TEXT PRIMARY KEY,
                source_kind            TEXT NOT NULL,
                cursor_text            TEXT NOT NULL DEFAULT '',
                last_sync_ts           INTEGER NOT NULL DEFAULT 0,
                last_ok_ts             INTEGER NOT NULL DEFAULT 0,
                last_error             TEXT,
                event_count            INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS ai_pricing_meta (
                source_name            TEXT PRIMARY KEY,
                tier                   TEXT NOT NULL,
                model_count            INTEGER NOT NULL DEFAULT 0,
                updated_at             INTEGER NOT NULL DEFAULT 0,
                last_error             TEXT
            );

            CREATE TABLE IF NOT EXISTS ai_reconcile_aliases (
                local_source_id        TEXT NOT NULL,
                local_model_raw        TEXT NOT NULL,
                domain_source_id       TEXT NOT NULL,
                domain_model_raw       TEXT NOT NULL,
                updated_at             INTEGER NOT NULL,
                PRIMARY KEY (local_source_id, local_model_raw, domain_source_id, domain_model_raw)
            ) WITHOUT ROWID;

            CREATE TABLE IF NOT EXISTS ai_reconcile_decisions (
                local_event_key        TEXT NOT NULL,
                domain_event_key       TEXT NOT NULL,
                verdict                TEXT NOT NULL CHECK (verdict IN ('duplicate', 'separate')),
                updated_at             INTEGER NOT NULL,
                PRIMARY KEY (local_event_key, domain_event_key)
            ) WITHOUT ROWID;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_dup_local ON ai_reconcile_decisions(local_event_key) WHERE verdict = 'duplicate';
            CREATE UNIQUE INDEX IF NOT EXISTS idx_dup_domain ON ai_reconcile_decisions(domain_event_key) WHERE verdict = 'duplicate';",
        )
        .map_err(|e| format!("初始化 AI 数据库表结构失败: {e}"))?;
        Ok(())
    }

    /// Frozen cutoff: any non-zero `hour_ts < cutoff` is read-only and must never be
    /// overwritten by re-aggregation from `ai_usage_events`.
    pub fn retention_cutoff_hour(now_ts: i64) -> i64 {
        floor_hour(now_ts.saturating_sub(AI_EVENT_RETENTION_DAYS * 86_400))
    }

    /// Atomically upserts events, recomputes affected `ai_usage_1h` buckets (skipping
    /// frozen buckets older than retention cutoff), and optionally persists source state
    /// inside the same transaction.
    pub fn upsert_events_and_state(
        &mut self,
        events: &[AiEventRecord],
        state_update: Option<&AiSourceStatusRow>,
        now_ts: i64,
    ) -> Result<usize, String> {
        let cutoff_hour = Self::retention_cutoff_hour(now_ts);
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启 AI 写入事务失败: {e}"))?;

        let mut affected_hours: HashSet<i64> = HashSet::new();
        let mut written = 0usize;

        {
            let mut lookup_stmt = tx
                .prepare_cached("SELECT hour_ts, pricing_tier FROM ai_usage_events WHERE event_key = ?1")
                .map_err(|e| format!("准备查询旧事件失败: {e}"))?;
            let mut upsert_stmt = tx
                .prepare_cached(
                    "INSERT INTO ai_usage_events (
                        event_key, shared_request_key, token_fields_known, ts, day, hour_ts,
                        duration_ms, timestamp_kind, usage_granularity, source_kind, source_id,
                        source_label, provider, model_raw, model_norm, service_tier,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        cache_write_1h_tokens, reasoning_tokens, request_count, raw_quota,
                        cost_usd, pricing_version, pricing_tier, total_input_tokens, total_output_tokens
                    ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6,
                        ?7, ?8, ?9, ?10, ?11,
                        ?12, ?13, ?14, ?15, ?16,
                        ?17, ?18, ?19, ?20,
                        ?21, ?22, ?23, ?24,
                        ?25, ?26, ?27, ?28, ?29
                    )
                    ON CONFLICT(event_key) DO UPDATE SET
                        shared_request_key = excluded.shared_request_key,
                        token_fields_known = excluded.token_fields_known,
                        ts = excluded.ts,
                        day = excluded.day,
                        hour_ts = excluded.hour_ts,
                        duration_ms = excluded.duration_ms,
                        timestamp_kind = excluded.timestamp_kind,
                        usage_granularity = excluded.usage_granularity,
                        source_kind = excluded.source_kind,
                        source_id = excluded.source_id,
                        source_label = excluded.source_label,
                        provider = excluded.provider,
                        model_raw = excluded.model_raw,
                        model_norm = excluded.model_norm,
                        service_tier = excluded.service_tier,
                        input_tokens = excluded.input_tokens,
                        output_tokens = excluded.output_tokens,
                        cache_read_tokens = excluded.cache_read_tokens,
                        cache_write_tokens = excluded.cache_write_tokens,
                        cache_write_1h_tokens = excluded.cache_write_1h_tokens,
                        reasoning_tokens = excluded.reasoning_tokens,
                        request_count = excluded.request_count,
                        raw_quota = excluded.raw_quota,
                        cost_usd = CASE
                            WHEN ai_usage_events.pricing_tier = 'L4_reported'
                                 AND excluded.pricing_tier <> 'L4_reported'
                            THEN ai_usage_events.cost_usd
                            ELSE excluded.cost_usd
                        END,
                        pricing_version = CASE
                            WHEN ai_usage_events.pricing_tier = 'L4_reported'
                                 AND excluded.pricing_tier <> 'L4_reported'
                            THEN ai_usage_events.pricing_version
                            ELSE excluded.pricing_version
                        END,
                        pricing_tier = CASE
                            WHEN ai_usage_events.pricing_tier = 'L4_reported'
                                 AND excluded.pricing_tier <> 'L4_reported'
                            THEN ai_usage_events.pricing_tier
                            ELSE excluded.pricing_tier
                        END,
                        total_input_tokens = excluded.total_input_tokens,
                        total_output_tokens = excluded.total_output_tokens",
                )
                .map_err(|e| format!("准备写入 AI 事件失败: {e}"))?;

            for ev in events {
                // Skip inserting dated events into already-frozen historical hours.
                if ev.hour_ts > 0 && ev.hour_ts < cutoff_hour {
                    continue;
                }
                let prev: Option<(i64, String)> = lookup_stmt
                    .query_row(params![ev.event_key], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
                    .map_err(|e| format!("读取旧事件失败: {e}"))?;
                if let Some((prev_hour, _)) = prev {
                    if prev_hour == 0 || prev_hour >= cutoff_hour {
                        affected_hours.insert(prev_hour);
                    }
                }
                if ev.hour_ts == 0 || ev.hour_ts >= cutoff_hour {
                    affected_hours.insert(ev.hour_ts);
                }

                upsert_stmt
                    .execute(params![
                        ev.event_key,
                        ev.shared_request_key,
                        ev.token_fields_known,
                        ev.ts,
                        ev.day,
                        ev.hour_ts,
                        ev.duration_ms,
                        ev.timestamp_kind.as_str(),
                        ev.usage_granularity.as_str(),
                        ev.source_kind,
                        ev.source_id,
                        ev.source_label,
                        ev.provider,
                        ev.model_raw,
                        ev.model_norm,
                        ev.service_tier,
                        ev.input_tokens.max(0),
                        ev.output_tokens.max(0),
                        ev.cache_read_tokens.max(0),
                        ev.cache_write_tokens.max(0),
                        ev.cache_write_1h_tokens.clamp(0, ev.cache_write_tokens.max(0)),
                        ev.reasoning_tokens.max(0),
                        ev.request_count,
                        ev.raw_quota,
                        ev.cost_usd,
                        ev.pricing_version,
                        ev.pricing_tier,
                        ev.total_input_tokens.max(0),
                        ev.total_output_tokens.max(0),
                    ])
                    .map_err(|e| format!("写入 AI 事件失败: {e}"))?;
                written += 1;
            }
        }

        recompute_hours_in_tx(&tx, &affected_hours, cutoff_hour)?;

        if let Some(st) = state_update {
            upsert_source_state_in_tx(&tx, st)?;
        }

        tx.commit().map_err(|e| format!("提交 AI 写入事务失败: {e}"))?;
        Ok(written)
    }

    /// Reprices non-`L4_reported` events inside the retention window whose `pricing_version`
    /// differs from `target_version`. Supports resumable interruption because already-updated
    /// rows keep `target_version`.
    pub fn reprice_stale_events<F>(
        &mut self,
        target_version: &str,
        now_ts: i64,
        batch_limit: usize,
        mut price_fn: F,
    ) -> Result<(usize, usize), String>
    where
        F: FnMut(&AiEventRecord) -> (Option<f64>, &'static str),
    {
        let cutoff_hour = Self::retention_cutoff_hour(now_ts);
        let candidates: Vec<AiEventRecord> = {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT event_key, shared_request_key, token_fields_known, ts, day, hour_ts,
                            duration_ms, timestamp_kind, usage_granularity, source_kind, source_id,
                            source_label, provider, model_raw, model_norm, service_tier,
                            input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                            cache_write_1h_tokens, reasoning_tokens, request_count, raw_quota,
                            cost_usd, pricing_version, pricing_tier, total_input_tokens, total_output_tokens
                     FROM ai_usage_events
                     WHERE pricing_tier <> ?1
                       AND (hour_ts = 0 OR hour_ts >= ?2)
                       AND (pricing_version IS NULL OR pricing_version <> ?3)
                     LIMIT ?4",
                )
                .map_err(|e| format!("准备查询待重估事件失败: {e}"))?;
            let rows = stmt
                .query_map(
                    params![AI_TIER_REPORTED, cutoff_hour, target_version, batch_limit as i64],
                    map_event_row,
                )
                .map_err(|e| format!("查询待重估事件失败: {e}"))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| format!("读取待重估事件失败: {e}"))?);
            }
            out
        };

        if candidates.is_empty() {
            return Ok((0, 0));
        }

        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启重估事务失败: {e}"))?;
        let mut affected_hours = HashSet::new();
        {
            let mut upd = tx
                .prepare_cached(
                    "UPDATE ai_usage_events
                     SET cost_usd = ?1, pricing_tier = ?2, pricing_version = ?3
                     WHERE event_key = ?4 AND pricing_tier <> ?5",
                )
                .map_err(|e| format!("准备更新重估金额失败: {e}"))?;
            for ev in &candidates {
                let (cost, tier) = price_fn(ev);
                upd.execute(params![cost, tier, target_version, ev.event_key, AI_TIER_REPORTED])
                    .map_err(|e| format!("更新重估金额失败: {e}"))?;
                affected_hours.insert(ev.hour_ts);
            }
        }
        recompute_hours_in_tx(&tx, &affected_hours, cutoff_hour)?;
        tx.commit().map_err(|e| format!("提交重估事务失败: {e}"))?;

        let count = candidates.len();
        let remaining: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM ai_usage_events
                 WHERE pricing_tier <> ?1
                   AND (hour_ts = 0 OR hour_ts >= ?2)
                   AND (pricing_version IS NULL OR pricing_version <> ?3)",
                params![AI_TIER_REPORTED, cutoff_hour, target_version],
                |r| r.get(0),
            )
            .unwrap_or(0);
        Ok((count, remaining.max(0) as usize))
    }

    /// Freezes aged full hours into `ai_usage_1h`, then removes aged events and their
    /// now-obsolete per-event reconciliation verdicts. Undated rows (`hour_ts = 0`) are
    /// never deleted by hourly retention cleanup.
    pub fn run_maintenance(&mut self, now_ts: i64) -> Result<usize, String> {
        let cutoff_hour = Self::retention_cutoff_hour(now_ts);
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启 AI 维护事务失败: {e}"))?;

        let aged_hours: Vec<i64> = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT DISTINCT hour_ts FROM ai_usage_events
                     WHERE hour_ts > 0 AND hour_ts < ?1",
                )
                .map_err(|e| format!("查询待冻结小时桶失败: {e}"))?;
            let rows = stmt
                .query_map(params![cutoff_hour], |r| r.get(0))
                .map_err(|e| format!("遍历待冻结小时桶失败: {e}"))?;
            let mut hrs = Vec::new();
            for row in rows {
                hrs.push(row.map_err(|e| format!("读取待冻结小时桶失败: {e}"))?);
            }
            hrs
        };

        if !aged_hours.is_empty() {
            // Recompute each aged full hour once right before deleting its detail rows.
            for &h in &aged_hours {
                recompute_single_hour_in_tx(&tx, h)?;
            }
            tx.execute(
                "DELETE FROM ai_reconcile_decisions
                 WHERE local_event_key IN (SELECT event_key FROM ai_usage_events WHERE hour_ts > 0 AND hour_ts < ?1)
                    OR domain_event_key IN (SELECT event_key FROM ai_usage_events WHERE hour_ts > 0 AND hour_ts < ?1)",
                params![cutoff_hour],
            )
            .map_err(|e| format!("清理过期对账裁决失败: {e}"))?;
        }

        let deleted = tx
            .execute(
                "DELETE FROM ai_usage_events WHERE hour_ts > 0 AND hour_ts < ?1",
                params![cutoff_hour],
            )
            .map_err(|e| format!("清理过期 AI 明细失败: {e}"))?;

        tx.commit().map_err(|e| format!("提交 AI 维护事务失败: {e}"))?;
        let _ = self
            .conn
            .execute_batch("PRAGMA incremental_vacuum(64); PRAGMA shrink_memory;");
        Ok(deleted)
    }

    pub fn upsert_source_state(&mut self, st: &AiSourceStatusRow) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启来源状态事务失败: {e}"))?;
        upsert_source_state_in_tx(&tx, st)?;
        tx.commit().map_err(|e| format!("提交来源状态失败: {e}"))
    }

    pub fn get_source_state(&self, source_id: &str) -> Result<Option<AiSourceStatusRow>, String> {
        self.conn
            .query_row(
                "SELECT source_id, source_kind, cursor_text, last_sync_ts, last_ok_ts, last_error, event_count
                 FROM ai_source_state WHERE source_id = ?1",
                params![source_id],
                map_source_state_row,
            )
            .optional()
            .map_err(|e| format!("读取来源游标失败: {e}"))
    }

    pub fn list_source_states(&self) -> Result<Vec<AiSourceStatusRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT source_id, source_kind, cursor_text, last_sync_ts, last_ok_ts, last_error, event_count
                 FROM ai_source_state ORDER BY source_kind, source_id",
            )
            .map_err(|e| format!("准备读取来源状态失败: {e}"))?;
        let rows = stmt
            .query_map([], map_source_state_row)
            .map_err(|e| format!("查询来源状态失败: {e}"))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn upsert_pricing_meta(&mut self, meta: &AiPricingMetaRow) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO ai_pricing_meta (source_name, tier, model_count, updated_at, last_error)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(source_name) DO UPDATE SET
                    tier = excluded.tier,
                    model_count = excluded.model_count,
                    updated_at = excluded.updated_at,
                    last_error = excluded.last_error",
                params![
                    meta.source_name,
                    meta.tier,
                    meta.model_count,
                    meta.updated_at,
                    meta.last_error,
                ],
            )
            .map_err(|e| format!("更新价格表状态失败: {e}"))?;
        Ok(())
    }

    pub fn list_pricing_meta(&self) -> Result<Vec<AiPricingMetaRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT source_name, tier, model_count, updated_at, last_error
                 FROM ai_pricing_meta ORDER BY tier, source_name",
            )
            .map_err(|e| format!("准备读取价格元数据失败: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AiPricingMetaRow {
                    source_name: r.get(0)?,
                    tier: r.get(1)?,
                    model_count: r.get(2)?,
                    updated_at: r.get(3)?,
                    last_error: r.get(4)?,
                })
            })
            .map_err(|e| format!("查询价格元数据失败: {e}"))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn query_ledger(
        &self,
        source_kind: &str,
        range: AiTimeRange,
        selected_day: Option<i32>,
        now_ts: i64,
    ) -> Result<AiLedgerSnapshot, String> {
        let (start_day, end_day) = match selected_day {
            Some(day) if day > 0 => (day, day),
            _ => (day_int_days_ago(now_ts, range.lookback_days()), local_day_int(now_ts)),
        };

        let totals = self.query_totals(source_kind, start_day, end_day)?;
        let undated = self.query_totals(source_kind, 0, 0)?;
        let by_source = self.query_grouped(source_kind, start_day, end_day, true)?;
        let by_model = self.query_grouped(source_kind, start_day, end_day, false)?;
        let timeline = self.query_timeline(source_kind, range, selected_day, start_day, end_day, now_ts)?;
        let (heatmap, active_days, streak_days) = self.query_heatmap(source_kind, now_ts)?;

        Ok(AiLedgerSnapshot {
            totals,
            undated,
            by_source,
            by_model,
            timeline,
            heatmap,
            active_days,
            streak_days,
        })
    }

    /// Queries up to 53 Monday-aligned calendar weeks ending with the week containing `now_ts`.
    fn query_heatmap(
        &self,
        source_kind: &str,
        now_ts: i64,
    ) -> Result<(Vec<AiHeatmapDay>, i64, i64), String> {
        let today = local_day_int(now_ts);
        let today_wd = weekday_mon0(today); // 0=Mon..=6=Sun
        let start_day = shift_day_int(today, -(52 * 7 + today_wd));

        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT day,
                        COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens + reasoning_tokens), 0),
                        CASE WHEN COUNT(*) > 0 AND COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
                        SUM(cost_usd),
                        COALESCE(SUM(unpriced_count), 0)
                 FROM ai_usage_1h
                 WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3
                 GROUP BY day
                 ORDER BY day ASC",
            )
            .map_err(|e| format!("准备 AI 热力图查询失败: {e}"))?;
        let mut by_day: HashMap<i32, AiHeatmapDay> = HashMap::new();
        let rows = stmt
            .query_map(params![source_kind, start_day, today], |r| {
                Ok(AiHeatmapDay {
                    day: r.get(0)?,
                    total_tokens: r.get(1)?,
                    request_count: r.get(2)?,
                    cost_usd: r.get(3)?,
                    unpriced_count: r.get(4)?,
                })
            })
            .map_err(|e| format!("执行 AI 热力图查询失败: {e}"))?;
        for item in rows.flatten() {
            if item.total_tokens > 0 || item.request_count.unwrap_or(0) > 0 {
                by_day.insert(item.day, item);
            }
        }

        let active_days = by_day.len() as i64;
        // Streak counts consecutive active days ending today (or yesterday if today is still empty).
        let mut streak_days = 0_i64;
        let mut cursor = if by_day.contains_key(&today) {
            today
        } else {
            shift_day_int(today, -1)
        };
        while cursor >= start_day && by_day.contains_key(&cursor) {
            streak_days += 1;
            cursor = shift_day_int(cursor, -1);
        }

        let mut cells: Vec<AiHeatmapDay> = by_day.into_values().collect();
        cells.sort_by_key(|c| c.day);
        Ok((cells, active_days, streak_days))
    }

    fn query_totals(&self, source_kind: &str, start_day: i32, end_day: i32) -> Result<AiTotals, String> {
        let row = self
            .conn
            .query_row(
                "SELECT
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(cache_write_tokens), 0),
                    COALESCE(SUM(cache_write_1h_tokens), 0),
                    COALESCE(SUM(reasoning_tokens), 0),
                    CASE WHEN COUNT(*) > 0 AND COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
                    COUNT(*),
                    SUM(cost_usd),
                    COALESCE(SUM(unpriced_count), 0)
                 FROM ai_usage_1h
                 WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3",
                params![source_kind, start_day, end_day],
                |r| {
                    Ok(AiTotals {
                        input_tokens: r.get(0)?,
                        output_tokens: r.get(1)?,
                        cache_read_tokens: r.get(2)?,
                        cache_write_tokens: r.get(3)?,
                        cache_write_1h_tokens: r.get(4)?,
                        reasoning_tokens: r.get(5)?,
                        request_count: r.get(6)?,
                        row_count: r.get(7)?,
                        cost_usd: r.get(8)?,
                        unpriced_count: r.get(9)?,
                        raw_quota: None,
                    })
                },
            )
            .map_err(|e| format!("查询 AI 总计失败: {e}"))?;
        let raw_quota: Option<i64> = self
            .conn
            .query_row(
                "SELECT SUM(raw_quota) FROM ai_usage_events
                 WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3 AND raw_quota IS NOT NULL",
                params![source_kind, start_day, end_day],
                |r| r.get(0),
            )
            .unwrap_or(None);
        Ok(AiTotals { raw_quota, ..row })
    }

    fn query_grouped(
        &self,
        source_kind: &str,
        start_day: i32,
        end_day: i32,
        group_by_source: bool,
    ) -> Result<Vec<AiGroupRow>, String> {
        let sql = if group_by_source {
            "SELECT source_id, '',
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(cache_write_tokens), 0),
                    COALESCE(SUM(cache_write_1h_tokens), 0),
                    COALESCE(SUM(reasoning_tokens), 0),
                    CASE WHEN COUNT(*) > 0 AND COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
                    COUNT(*),
                    SUM(cost_usd),
                    COALESCE(SUM(unpriced_count), 0)
             FROM ai_usage_1h
             WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3
             GROUP BY source_id
             ORDER BY (SUM(input_tokens) + SUM(output_tokens) + SUM(cache_read_tokens) + SUM(cache_write_tokens) + SUM(reasoning_tokens)) DESC
             LIMIT 100"
        } else {
            "SELECT model_norm, provider,
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(cache_write_tokens), 0),
                    COALESCE(SUM(cache_write_1h_tokens), 0),
                    COALESCE(SUM(reasoning_tokens), 0),
                    CASE WHEN COUNT(*) > 0 AND COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
                    COUNT(*),
                    SUM(cost_usd),
                    COALESCE(SUM(unpriced_count), 0)
             FROM ai_usage_1h
             WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3
             GROUP BY model_norm, provider
             ORDER BY (SUM(input_tokens) + SUM(output_tokens) + SUM(cache_read_tokens) + SUM(cache_write_tokens) + SUM(reasoning_tokens)) DESC
             LIMIT 100"
        };
        let mut stmt = self
            .conn
            .prepare_cached(sql)
            .map_err(|e| format!("准备 AI 分组查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![source_kind, start_day, end_day], |r| {
                let key: String = r.get(0)?;
                let provider: String = r.get(1)?;
                Ok(AiGroupRow {
                    label: key.clone(),
                    key,
                    provider,
                    totals: AiTotals {
                        input_tokens: r.get(2)?,
                        output_tokens: r.get(3)?,
                        cache_read_tokens: r.get(4)?,
                        cache_write_tokens: r.get(5)?,
                        cache_write_1h_tokens: r.get(6)?,
                        reasoning_tokens: r.get(7)?,
                        request_count: r.get(8)?,
                        row_count: r.get(9)?,
                        cost_usd: r.get(10)?,
                        unpriced_count: r.get(11)?,
                        raw_quota: None,
                    },
                })
            })
            .map_err(|e| format!("执行 AI 分组查询失败: {e}"))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    fn query_timeline(
        &self,
        source_kind: &str,
        range: AiTimeRange,
        selected_day: Option<i32>,
        start_day: i32,
        end_day: i32,
        now_ts: i64,
    ) -> Result<Vec<AiTimePoint>, String> {
        let mut buckets: BTreeMap<i64, AiTimePoint> = BTreeMap::new();
        let is_day = selected_day.is_none() && !matches!(range, AiTimeRange::Today | AiTimeRange::Days7);
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<AiTimePoint> {
            let key: i64 = r.get(0)?;
            let inp: i64 = r.get(1)?;
            let out: i64 = r.get(2)?;
            let cr: i64 = r.get(3)?;
            let cw: i64 = r.get(4)?;
            let reas: i64 = r.get(5)?;
            let req: Option<i64> = r.get(6)?;
            let cost: Option<f64> = r.get(7)?;
            let unpriced: i64 = r.get(8)?;
            let total = inp
                .saturating_add(out)
                .saturating_add(cr)
                .saturating_add(cw)
                .saturating_add(reas);
            Ok(AiTimePoint {
                key,
                is_day,
                total_tokens: total,
                input_tokens: inp,
                output_tokens: out,
                cache_read_tokens: cr,
                cache_write_tokens: cw,
                reasoning_tokens: reas,
                request_count: req,
                cost_usd: cost,
                unpriced_count: unpriced,
            })
        };

        if is_day {
            let days = range.lookback_days();
            for i in (0..=days).rev() {
                let d = day_int_days_ago(now_ts, i) as i64;
                buckets.insert(
                    d,
                    AiTimePoint {
                        key: d,
                        is_day: true,
                        ..Default::default()
                    },
                );
            }
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT day,
                            COALESCE(SUM(input_tokens), 0),
                            COALESCE(SUM(output_tokens), 0),
                            COALESCE(SUM(cache_read_tokens), 0),
                            COALESCE(SUM(cache_write_tokens), 0),
                            COALESCE(SUM(reasoning_tokens), 0),
                            CASE WHEN COUNT(*) > 0 AND COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
                            SUM(cost_usd),
                            COALESCE(SUM(unpriced_count), 0)
                     FROM ai_usage_1h
                     WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3
                     GROUP BY day",
                )
                .map_err(|e| format!("准备 AI 日趋势查询失败: {e}"))?;
            let rows = stmt
                .query_map(params![source_kind, start_day, end_day], map_row)
                .map_err(|e| format!("执行 AI 日趋势查询失败: {e}"))?;
            for pt in rows.flatten() {
                buckets.insert(pt.key, pt);
            }
        } else {
            // Strict natural calendar day (00:00..=23:00) for Today and selected day drill-down;
            // rolling 7*24h window for Days7.
            let (start_h, end_h) = if let Some(day) = selected_day.filter(|&d| d > 0) {
                let s = floor_hour(day_int_to_local_start_ts(day));
                (s, s + 23 * 3600)
            } else if matches!(range, AiTimeRange::Today) {
                let s = floor_hour(local_day_start_ts(now_ts));
                (s, s + 23 * 3600)
            } else {
                let e = floor_hour(now_ts);
                (e.saturating_sub((24 * 7 - 1) * 3600), e)
            };
            let mut h = start_h;
            while h <= end_h {
                buckets.insert(
                    h,
                    AiTimePoint {
                        key: h,
                        is_day: false,
                        ..Default::default()
                    },
                );
                h += 3600;
            }
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT hour_ts,
                            COALESCE(SUM(input_tokens), 0),
                            COALESCE(SUM(output_tokens), 0),
                            COALESCE(SUM(cache_read_tokens), 0),
                            COALESCE(SUM(cache_write_tokens), 0),
                            COALESCE(SUM(reasoning_tokens), 0),
                            CASE WHEN COUNT(*) > 0 AND COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
                            SUM(cost_usd),
                            COALESCE(SUM(unpriced_count), 0)
                     FROM ai_usage_1h
                     WHERE source_kind = ?1 AND hour_ts >= ?2 AND hour_ts <= ?3
                     GROUP BY hour_ts",
                )
                .map_err(|e| format!("准备 AI 小时趋势查询失败: {e}"))?;
            let rows = stmt
                .query_map(params![source_kind, start_h, end_h], map_row)
                .map_err(|e| format!("执行 AI 小时趋势查询失败: {e}"))?;
            for pt in rows.flatten() {
                buckets.insert(pt.key, pt);
            }
        }
        Ok(buckets.into_values().collect())
    }

    pub fn query_events_for_range(
        &self,
        source_kind: &str,
        start_day: i32,
        end_day: i32,
    ) -> Result<Vec<AiEventRecord>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT event_key, shared_request_key, token_fields_known, ts, day, hour_ts,
                        duration_ms, timestamp_kind, usage_granularity, source_kind, source_id,
                        source_label, provider, model_raw, model_norm, service_tier,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        cache_write_1h_tokens, reasoning_tokens, request_count, raw_quota,
                        cost_usd, pricing_version, pricing_tier, total_input_tokens, total_output_tokens
                 FROM ai_usage_events
                 WHERE source_kind = ?1 AND day >= ?2 AND day <= ?3
                 ORDER BY ts ASC",
            )
            .map_err(|e| format!("准备查询 AI 明细失败: {e}"))?;
        let rows = stmt
            .query_map(params![source_kind, start_day, end_day], map_event_row)
            .map_err(|e| format!("执行 AI 明细查询失败: {e}"))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn load_reconcile_aliases(&self) -> Result<HashSet<(String, String, String, String)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT local_source_id, local_model_raw, domain_source_id, domain_model_raw FROM ai_reconcile_aliases")
            .map_err(|e| format!("准备读取模型别名失败: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("读取模型别名失败: {e}"))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn load_reconcile_decisions(&self) -> Result<Vec<(String, String, String)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT local_event_key, domain_event_key, verdict FROM ai_reconcile_decisions")
            .map_err(|e| format!("准备读取对账裁决失败: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("读取对账裁决失败: {e}"))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn record_reconcile_decision(
        &mut self,
        local: &AiEventRecord,
        domain: &AiEventRecord,
        verdict: &str,
        now_ts: i64,
    ) -> Result<(), String> {
        if verdict != "duplicate" && verdict != "separate" {
            return Err("无效的裁决状态".to_string());
        }
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启裁决事务失败: {e}"))?;
        tx.execute(
            "INSERT INTO ai_reconcile_decisions (local_event_key, domain_event_key, verdict, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(local_event_key, domain_event_key) DO UPDATE SET
                verdict = excluded.verdict,
                updated_at = excluded.updated_at",
            params![local.event_key, domain.event_key, verdict, now_ts],
        )
        .map_err(|e| format!("保存对账裁决失败: {e}"))?;
        // Aliases assist future candidate sorting only; they never auto-deduct.
        if verdict == "duplicate" {
            tx.execute(
                "INSERT INTO ai_reconcile_aliases (local_source_id, local_model_raw, domain_source_id, domain_model_raw, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(local_source_id, local_model_raw, domain_source_id, domain_model_raw) DO UPDATE SET
                    updated_at = excluded.updated_at",
                params![
                    local.source_id,
                    local.model_raw,
                    domain.source_id,
                    domain.model_raw,
                    now_ts
                ],
            )
            .map_err(|e| format!("保存模型别名记忆失败: {e}"))?;
        }
        tx.commit().map_err(|e| format!("提交对账裁决失败: {e}"))
    }

    pub fn clear_domain_data(&mut self, domain_source_id: &str) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启清理域名事务失败: {e}"))?;
        tx.execute(
            "DELETE FROM ai_reconcile_decisions
             WHERE domain_event_key IN (SELECT event_key FROM ai_usage_events WHERE source_id = ?1)",
            params![domain_source_id],
        )
        .map_err(|e| format!("清理域名裁决失败: {e}"))?;
        tx.execute(
            "DELETE FROM ai_usage_events WHERE source_id = ?1",
            params![domain_source_id],
        )
        .map_err(|e| format!("清理域名明细失败: {e}"))?;
        tx.execute(
            "DELETE FROM ai_usage_1h WHERE source_id = ?1",
            params![domain_source_id],
        )
        .map_err(|e| format!("清理域名聚合失败: {e}"))?;
        tx.execute(
            "DELETE FROM ai_source_state WHERE source_id = ?1",
            params![domain_source_id],
        )
        .map_err(|e| format!("清理域名游标失败: {e}"))?;
        tx.execute(
            "DELETE FROM ai_reconcile_aliases WHERE domain_source_id = ?1",
            params![domain_source_id],
        )
        .map_err(|e| format!("清理域名别名失败: {e}"))?;
        tx.commit().map_err(|e| format!("提交域名清理失败: {e}"))
    }

    pub fn clear_all_ai_data(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "BEGIN IMMEDIATE;
                 DELETE FROM ai_usage_events;
                 DELETE FROM ai_usage_1h;
                 DELETE FROM ai_source_state;
                 DELETE FROM ai_reconcile_aliases;
                 DELETE FROM ai_reconcile_decisions;
                 COMMIT;
                 VACUUM;",
            )
            .map_err(|e| format!("清空 AI 统计数据失败: {e}"))
    }

    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }
}

fn upsert_source_state_in_tx(
    tx: &rusqlite::Transaction<'_>,
    st: &AiSourceStatusRow,
) -> Result<(), String> {
    tx.execute(
        "INSERT INTO ai_source_state (source_id, source_kind, cursor_text, last_sync_ts, last_ok_ts, last_error, event_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(source_id) DO UPDATE SET
            source_kind = excluded.source_kind,
            cursor_text = excluded.cursor_text,
            last_sync_ts = excluded.last_sync_ts,
            last_ok_ts = CASE WHEN excluded.last_ok_ts > 0 THEN excluded.last_ok_ts ELSE ai_source_state.last_ok_ts END,
            last_error = excluded.last_error,
            event_count = excluded.event_count",
        params![
            st.source_id,
            st.source_kind,
            st.cursor_text,
            st.last_sync_ts,
            st.last_ok_ts,
            st.last_error,
            st.event_count,
        ],
    )
    .map_err(|e| format!("更新来源状态失败: {e}"))?;
    Ok(())
}

fn recompute_hours_in_tx(
    tx: &rusqlite::Transaction<'_>,
    hours: &HashSet<i64>,
    cutoff_hour: i64,
) -> Result<(), String> {
    for &h in hours {
        // Never overwrite frozen historical buckets beyond retention.
        if h > 0 && h < cutoff_hour {
            continue;
        }
        recompute_single_hour_in_tx(tx, h)?;
    }
    Ok(())
}

fn recompute_single_hour_in_tx(tx: &rusqlite::Transaction<'_>, hour_ts: i64) -> Result<(), String> {
    tx.execute("DELETE FROM ai_usage_1h WHERE hour_ts = ?1", params![hour_ts])
        .map_err(|e| format!("删除旧小时聚合失败: {e}"))?;
    let day = if hour_ts == 0 {
        0
    } else {
        local_day_int(hour_ts)
    };
    tx.execute(
        "INSERT INTO ai_usage_1h (
            hour_ts, day, source_kind, source_id, model_norm, provider,
            input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
            cache_write_1h_tokens, reasoning_tokens, request_count, cost_usd, unpriced_count
        )
        SELECT
            ?1, ?2, source_kind, source_id, model_norm, provider,
            SUM(input_tokens),
            SUM(output_tokens),
            SUM(cache_read_tokens),
            SUM(cache_write_tokens),
            SUM(cache_write_1h_tokens),
            SUM(reasoning_tokens),
            CASE WHEN COUNT(request_count) = COUNT(*) THEN SUM(request_count) ELSE NULL END,
            SUM(cost_usd),
            SUM(CASE WHEN cost_usd IS NULL THEN 1 ELSE 0 END)
        FROM ai_usage_events
        WHERE hour_ts = ?1
        GROUP BY source_kind, source_id, model_norm, provider",
        params![hour_ts, day],
    )
    .map_err(|e| format!("重算小时聚合失败: {e}"))?;
    Ok(())
}

fn map_event_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiEventRecord> {
    Ok(AiEventRecord {
        event_key: r.get(0)?,
        shared_request_key: r.get(1)?,
        token_fields_known: r.get(2)?,
        ts: r.get(3)?,
        day: r.get(4)?,
        hour_ts: r.get(5)?,
        duration_ms: r.get(6)?,
        timestamp_kind: AiTimestampKind::parse(&r.get::<_, String>(7)?),
        usage_granularity: AiUsageGranularity::parse(&r.get::<_, String>(8)?),
        source_kind: r.get(9)?,
        source_id: r.get(10)?,
        source_label: r.get(11)?,
        provider: r.get(12)?,
        model_raw: r.get(13)?,
        model_norm: r.get(14)?,
        service_tier: r.get(15)?,
        input_tokens: r.get(16)?,
        output_tokens: r.get(17)?,
        cache_read_tokens: r.get(18)?,
        cache_write_tokens: r.get(19)?,
        cache_write_1h_tokens: r.get(20)?,
        reasoning_tokens: r.get(21)?,
        request_count: r.get(22)?,
        raw_quota: r.get(23)?,
        cost_usd: r.get(24)?,
        pricing_version: r.get(25)?,
        pricing_tier: r.get(26)?,
        total_input_tokens: r.get(27)?,
        total_output_tokens: r.get(28)?,
    })
}

fn map_source_state_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiSourceStatusRow> {
    Ok(AiSourceStatusRow {
        source_id: r.get(0)?,
        source_kind: r.get(1)?,
        cursor_text: r.get(2)?,
        last_sync_ts: r.get(3)?,
        last_ok_ts: r.get(4)?,
        last_error: r.get(5)?,
        event_count: r.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{AI_SOURCE_CUSTOM_DOMAIN_API, AI_SOURCE_LOCAL_TOOL, AI_TIER_NONE};

    fn sample_event(key: &str, ts: i64, cost: Option<f64>, tier: &str) -> AiEventRecord {
        let day = if ts > 0 { local_day_int(ts) } else { 0 };
        let hour_ts = if ts > 0 { floor_hour(ts) } else { 0 };
        AiEventRecord {
            event_key: key.to_string(),
            token_fields_known: "[\"input\",\"output\"]".to_string(),
            ts,
            day,
            hour_ts,
            timestamp_kind: AiTimestampKind::End,
            usage_granularity: AiUsageGranularity::Request,
            source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
            source_id: "claude".to_string(),
            source_label: "Claude Code".to_string(),
            provider: "anthropic".to_string(),
            model_raw: "claude-sonnet-4-6".to_string(),
            model_norm: "claude-sonnet-4-6".to_string(),
            input_tokens: 100,
            output_tokens: 50,
            request_count: Some(1),
            cost_usd: cost,
            pricing_version: Some("v1".to_string()),
            pricing_tier: tier.to_string(),
            total_input_tokens: 100,
            total_output_tokens: 50,
            ..Default::default()
        }
    }

    #[test]
    fn distinguishes_unknown_cost_from_zero_and_protects_reported() {
        let mut db = AiDb::open_path(Path::new(":memory:")).expect("open mem");
        let now = 1_798_800_000_i64;
        let e1 = sample_event("e1", now, None, AI_TIER_NONE);
        let e2 = sample_event("e2", now, Some(0.0), AI_TIER_REPORTED);
        db.upsert_events_and_state(&[e1, e2], None, now).expect("upsert");

        let snap = db
            .query_ledger(AI_SOURCE_LOCAL_TOOL, AiTimeRange::Today, None, now)
            .expect("query");
        assert_eq!(snap.totals.cost_usd, Some(0.0));
        assert_eq!(snap.totals.unpriced_count, 1);
        assert_eq!(snap.timeline.len(), 24);
        assert_eq!(snap.timeline[0].key, floor_hour(local_day_start_ts(now)));
        assert_eq!(snap.active_days, 1);
        assert_eq!(snap.streak_days, 1);

        // Repricing updates e1 (unpriced) but never overwrites e2 (L4_reported).
        let (updated, remaining) = db
            .reprice_stale_events("v2", now, 100, |_| (Some(0.25), "L1_live"))
            .expect("reprice");
        assert_eq!(updated, 1);
        assert_eq!(remaining, 0);

        let snap2 = db
            .query_ledger(AI_SOURCE_LOCAL_TOOL, AiTimeRange::Today, None, now)
            .expect("query2");
        assert_eq!(snap2.totals.cost_usd, Some(0.25));
        assert_eq!(snap2.totals.unpriced_count, 0);
    }

    #[test]
    fn freezes_aged_hours_and_keeps_undated_isolated() {
        let mut db = AiDb::open_path(Path::new(":memory:")).expect("open mem");
        let now = 1_798_800_000_i64;
        let old_ts = now - 100 * 86_400;
        let old_ev = sample_event("old", old_ts, Some(1.5), AI_TIER_REPORTED);
        let undated = sample_event("undated", 0, None, AI_TIER_NONE);
        db.upsert_events_and_state(&[old_ev, undated], None, old_ts)
            .expect("insert old");

        let deleted = db.run_maintenance(now).expect("maintenance");
        assert_eq!(deleted, 1);

        // Aged hour remains in ai_usage_1h even after detail deletion.
        let old_hour = floor_hour(old_ts);
        let cost: Option<f64> = db
            .conn
            .query_row(
                "SELECT cost_usd FROM ai_usage_1h WHERE hour_ts = ?1",
                params![old_hour],
                |r| r.get(0),
            )
            .expect("frozen row survives");
        assert_eq!(cost, Some(1.5));

        // Undated row stays out of dated timeline and is visible in `undated`.
        let snap = db
            .query_ledger(AI_SOURCE_LOCAL_TOOL, AiTimeRange::Days90, None, now)
            .expect("snap");
        assert_eq!(snap.totals.total_tokens(), 0);
        assert_eq!(snap.undated.total_tokens(), 150);
    }

    #[test]
    fn unique_duplicate_constraint_and_separate_verdict() {
        let mut db = AiDb::open_path(Path::new(":memory:")).expect("open mem");
        let now = 1_798_800_000_i64;
        let a = sample_event("loc-a", now, None, AI_TIER_NONE);
        let mut x = sample_event("dom-x", now, Some(0.1), AI_TIER_REPORTED);
        x.source_kind = AI_SOURCE_CUSTOM_DOMAIN_API.to_string();
        x.source_id = "domain:d1".to_string();
        let mut y = x.clone();
        y.event_key = "dom-y".to_string();

        db.record_reconcile_decision(&a, &x, "duplicate", now)
            .expect("dup ok");
        assert!(db
            .record_reconcile_decision(&a, &y, "duplicate", now)
            .is_err());
        db.record_reconcile_decision(&a, &y, "separate", now)
            .expect("separate ok");
        assert_eq!(db.load_reconcile_aliases().expect("aliases").len(), 1);
    }
}
