use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::contracts::{
    day_int_days_ago, floor_hour, floor_minute, local_day_int, AiDomainAppTraffic,
    AiDomainTrafficSummary, AiTimeRange, AppDetailData, AppRankingRow, AppRecord,
    BucketGranularity, CustomAiDomainConfig, HostDetailRow, RouteBreakdownRow, RouteFilter,
    SubProcessRow, TimeRange, TimelineData, TimelinePoint, RETENTION_1H_DAYS, RETENTION_1M_HOURS,
    RETENTION_HOST_1D_DAYS, RETENTION_HOST_1H_HOURS, UNATTRIBUTED_APP_ID, UNATTRIBUTED_APP_KEY,
    UNATTRIBUTED_DISPLAY_NAME,
};
use crate::storage::settings::{ensure_private_dir, set_private_file};

const DB_FILE_NAME: &str = "traffic.db";
const BATCH_SHRINK_THRESHOLD: usize = 256;
const BATCH_SHRINK_TARGET: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTrafficKey {
    pub bucket_ts: i64,
    pub day: i32,
    pub app_id: i64,
    pub route_type: i32,
    pub proxy_node: String,
    pub proxy_group: String,
}

trait AppTrafficKeyView {
    fn key_parts(&self) -> (i64, i32, i64, i32, &str, &str);
}

impl AppTrafficKeyView for AppTrafficKey {
    #[inline]
    fn key_parts(&self) -> (i64, i32, i64, i32, &str, &str) {
        (
            self.bucket_ts,
            self.day,
            self.app_id,
            self.route_type,
            self.proxy_node.as_str(),
            self.proxy_group.as_str(),
        )
    }
}

struct AppTrafficKeyRef<'a>(i64, i32, i64, i32, &'a str, &'a str);

impl AppTrafficKeyView for AppTrafficKeyRef<'_> {
    #[inline]
    fn key_parts(&self) -> (i64, i32, i64, i32, &str, &str) {
        (self.0, self.1, self.2, self.3, self.4, self.5)
    }
}

impl Hash for AppTrafficKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

impl<'a> Borrow<dyn AppTrafficKeyView + 'a> for AppTrafficKey {
    #[inline]
    fn borrow(&self) -> &(dyn AppTrafficKeyView + 'a) {
        self
    }
}

impl Hash for dyn AppTrafficKeyView + '_ {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

impl PartialEq for dyn AppTrafficKeyView + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn AppTrafficKeyView + '_ {}

#[derive(Debug, Clone, Default)]
pub struct AppTrafficDelta {
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostTrafficKey {
    pub bucket_ts: i64,
    pub app_id: i64,
    pub host: String,
    pub route_type: i32,
    pub proxy_node: String,
    pub rule: String,
    pub sub_process: String,
}

trait HostTrafficKeyView {
    fn key_parts(&self) -> (i64, i64, &str, i32, &str, &str, &str);
}

impl HostTrafficKeyView for HostTrafficKey {
    #[inline]
    fn key_parts(&self) -> (i64, i64, &str, i32, &str, &str, &str) {
        (
            self.bucket_ts,
            self.app_id,
            self.host.as_str(),
            self.route_type,
            self.proxy_node.as_str(),
            self.rule.as_str(),
            self.sub_process.as_str(),
        )
    }
}

struct HostTrafficKeyRef<'a>(i64, i64, &'a str, i32, &'a str, &'a str, &'a str);

impl HostTrafficKeyView for HostTrafficKeyRef<'_> {
    #[inline]
    fn key_parts(&self) -> (i64, i64, &str, i32, &str, &str, &str) {
        (self.0, self.1, self.2, self.3, self.4, self.5, self.6)
    }
}

impl Hash for HostTrafficKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

impl<'a> Borrow<dyn HostTrafficKeyView + 'a> for HostTrafficKey {
    #[inline]
    fn borrow(&self) -> &(dyn HostTrafficKeyView + 'a) {
        self
    }
}

impl Hash for dyn HostTrafficKeyView + '_ {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

impl PartialEq for dyn HostTrafficKeyView + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn HostTrafficKeyView + '_ {}

#[derive(Debug, Clone, Default)]
pub struct HostTrafficDelta {
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
}

#[derive(Debug, Clone, Default)]
pub struct FlushBatch {
    pub apps: HashMap<AppTrafficKey, AppTrafficDelta>,
    pub hosts: HashMap<HostTrafficKey, HostTrafficDelta>,
}

impl FlushBatch {
    pub fn is_empty(&self) -> bool {
        self.apps.is_empty() && self.hosts.is_empty()
    }

    pub fn clear(&mut self) {
        self.apps.clear();
        if self.apps.capacity() > BATCH_SHRINK_THRESHOLD {
            self.apps.shrink_to(BATCH_SHRINK_TARGET);
        }
        self.hosts.clear();
        if self.hosts.capacity() > BATCH_SHRINK_THRESHOLD {
            self.hosts.shrink_to(BATCH_SHRINK_TARGET);
        }
    }

    /// Zero-allocation update on existing keys; allocates Strings only when inserting a new key.
    #[allow(clippy::too_many_arguments)]
    pub fn add_app_delta(
        &mut self,
        bucket_ts: i64,
        day: i32,
        app_id: i64,
        route_type: i32,
        proxy_node: &str,
        proxy_group: &str,
        delta_up: u64,
        delta_down: u64,
        is_new: bool,
    ) {
        let lookup = AppTrafficKeyRef(bucket_ts, day, app_id, route_type, proxy_node, proxy_group);
        if let Some(entry) = self.apps.get_mut(&lookup as &dyn AppTrafficKeyView) {
            entry.up_bytes = entry.up_bytes.saturating_add(delta_up);
            entry.down_bytes = entry.down_bytes.saturating_add(delta_down);
            if is_new {
                entry.conn_count = entry.conn_count.saturating_add(1);
            }
            return;
        }
        self.apps.insert(
            AppTrafficKey {
                bucket_ts,
                day,
                app_id,
                route_type,
                proxy_node: proxy_node.to_string(),
                proxy_group: proxy_group.to_string(),
            },
            AppTrafficDelta {
                up_bytes: delta_up,
                down_bytes: delta_down,
                conn_count: u64::from(is_new),
            },
        );
    }

    /// Zero-allocation update on existing keys; allocates Strings only when inserting a new key.
    #[allow(clippy::too_many_arguments)]
    pub fn add_host_delta(
        &mut self,
        bucket_ts: i64,
        app_id: i64,
        host: &str,
        route_type: i32,
        proxy_node: &str,
        rule: &str,
        sub_process: &str,
        delta_up: u64,
        delta_down: u64,
        is_new: bool,
    ) {
        let lookup =
            HostTrafficKeyRef(bucket_ts, app_id, host, route_type, proxy_node, rule, sub_process);
        if let Some(entry) = self.hosts.get_mut(&lookup as &dyn HostTrafficKeyView) {
            entry.up_bytes = entry.up_bytes.saturating_add(delta_up);
            entry.down_bytes = entry.down_bytes.saturating_add(delta_down);
            if is_new {
                entry.conn_count = entry.conn_count.saturating_add(1);
            }
            return;
        }
        self.hosts.insert(
            HostTrafficKey {
                bucket_ts,
                app_id,
                host: host.to_string(),
                route_type,
                proxy_node: proxy_node.to_string(),
                rule: rule.to_string(),
                sub_process: sub_process.to_string(),
            },
            HostTrafficDelta {
                up_bytes: delta_up,
                down_bytes: delta_down,
                conn_count: u64::from(is_new),
            },
        );
    }
}

pub struct TrafficDb {
    conn: Connection,
    path: PathBuf,
    app_id_cache: HashMap<String, i64>,
}

impl TrafficDb {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        ensure_private_dir(data_dir)?;
        let path = data_dir.join(DB_FILE_NAME);
        Self::open_path(&path)
    }

    pub fn open_path(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let conn = Connection::open(path).map_err(|e| format!("打开数据库失败: {e}"))?;
        set_private_file(path);
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("设置数据库超时失败: {e}"))?;

        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = OFF;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -512;",
        )
        .map_err(|e| format!("初始化 PRAGMA 失败: {e}"))?;

        Self::init_schema(&conn)?;
        set_private_file(path);
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        let shm = PathBuf::from(format!("{}-shm", path.display()));
        if wal.exists() {
            set_private_file(&wal);
        }
        if shm.exists() {
            set_private_file(&shm);
        }

        let mut db = Self {
            conn,
            path: path.to_path_buf(),
            app_id_cache: HashMap::new(),
        };
        db.preload_app_cache()?;
        Ok(db)
    }

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    fn init_schema(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS apps (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                app_key      TEXT NOT NULL UNIQUE,
                display_name TEXT NOT NULL,
                category     TEXT NOT NULL,
                icon_hash    TEXT,
                updated_at   INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS traffic_1m (
                bucket_ts   INTEGER NOT NULL,
                app_id      INTEGER NOT NULL,
                route_type  INTEGER NOT NULL,
                up_bytes    INTEGER NOT NULL DEFAULT 0,
                down_bytes  INTEGER NOT NULL DEFAULT 0,
                conn_count  INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (bucket_ts, app_id, route_type)
            ) WITHOUT ROWID;

            CREATE TABLE IF NOT EXISTS traffic_1h (
                bucket_ts   INTEGER NOT NULL,
                app_id      INTEGER NOT NULL,
                route_type  INTEGER NOT NULL,
                proxy_node  TEXT NOT NULL DEFAULT '',
                up_bytes    INTEGER NOT NULL DEFAULT 0,
                down_bytes  INTEGER NOT NULL DEFAULT 0,
                conn_count  INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (bucket_ts, app_id, route_type, proxy_node)
            ) WITHOUT ROWID;

            CREATE TABLE IF NOT EXISTS traffic_1d (
                day         INTEGER NOT NULL,
                app_id      INTEGER NOT NULL,
                route_type  INTEGER NOT NULL,
                proxy_group TEXT NOT NULL DEFAULT '',
                up_bytes    INTEGER NOT NULL DEFAULT 0,
                down_bytes  INTEGER NOT NULL DEFAULT 0,
                conn_count  INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (day, app_id, route_type, proxy_group)
            ) WITHOUT ROWID;

            CREATE TABLE IF NOT EXISTS app_host_1h (
                bucket_ts    INTEGER NOT NULL,
                app_id       INTEGER NOT NULL,
                host         TEXT NOT NULL,
                route_type   INTEGER NOT NULL,
                proxy_node   TEXT NOT NULL DEFAULT '',
                rule         TEXT NOT NULL DEFAULT '',
                sub_process  TEXT NOT NULL DEFAULT '',
                up_bytes     INTEGER NOT NULL DEFAULT 0,
                down_bytes   INTEGER NOT NULL DEFAULT 0,
                conn_count   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (bucket_ts, app_id, host, route_type, proxy_node, sub_process)
            ) WITHOUT ROWID;

            CREATE TABLE IF NOT EXISTS app_host_1d (
                day          INTEGER NOT NULL,
                app_id       INTEGER NOT NULL,
                host         TEXT NOT NULL,
                route_type   INTEGER NOT NULL,
                proxy_node   TEXT NOT NULL DEFAULT '',
                rule         TEXT NOT NULL DEFAULT '',
                sub_process  TEXT NOT NULL DEFAULT '',
                up_bytes     INTEGER NOT NULL DEFAULT 0,
                down_bytes   INTEGER NOT NULL DEFAULT 0,
                conn_count   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (day, app_id, host, route_type, proxy_node, sub_process)
            ) WITHOUT ROWID;

            CREATE INDEX IF NOT EXISTS idx_traffic_1m_app ON traffic_1m (app_id, bucket_ts);
            CREATE INDEX IF NOT EXISTS idx_traffic_1h_app ON traffic_1h (app_id, bucket_ts);
            CREATE INDEX IF NOT EXISTS idx_traffic_1d_app ON traffic_1d (app_id, day);
            CREATE INDEX IF NOT EXISTS idx_app_host_1h_lookup ON app_host_1h (app_id, bucket_ts);
            CREATE INDEX IF NOT EXISTS idx_app_host_1d_lookup ON app_host_1d (app_id, day);",
        )
        .map_err(|e| format!("初始化数据库表结构失败: {e}"))?;

        conn.execute(
            "INSERT OR IGNORE INTO apps (id, app_key, display_name, category, icon_hash, updated_at)
             VALUES (?1, ?2, ?3, 'unattributed', NULL, 0)",
            params![UNATTRIBUTED_APP_ID, UNATTRIBUTED_APP_KEY, UNATTRIBUTED_DISPLAY_NAME],
        )
        .map_err(|e| format!("写入兜底应用记录失败: {e}"))?;
        Ok(())
    }

    fn preload_app_cache(&mut self) -> Result<(), String> {
        self.app_id_cache.clear();
        let mut stmt = self
            .conn
            .prepare("SELECT id, app_key FROM apps")
            .map_err(|e| format!("读取应用缓存失败: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("查询应用缓存失败: {e}"))?;
        for (id, key) in rows.flatten() {
            self.app_id_cache.insert(key, id);
        }
        self.app_id_cache
            .insert(UNATTRIBUTED_APP_KEY.to_string(), UNATTRIBUTED_APP_ID);
        Ok(())
    }

    pub fn ensure_app(
        &mut self,
        app_key: &str,
        display_name: &str,
        category: &str,
        icon_hash: Option<&str>,
        now_ts: i64,
    ) -> Result<i64, String> {
        if app_key == UNATTRIBUTED_APP_KEY {
            return Ok(UNATTRIBUTED_APP_ID);
        }
        if let Some(&id) = self.app_id_cache.get(app_key) {
            if icon_hash.is_some() {
                if let Ok(mut stmt) = self.conn.prepare_cached(
                    "UPDATE apps SET icon_hash = COALESCE(icon_hash, ?1), updated_at = ?2 WHERE id = ?3",
                ) {
                    let _ = stmt.execute(params![icon_hash, now_ts, id]);
                }
            }
            return Ok(id);
        }
        let existing: Option<i64> = {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT id FROM apps WHERE app_key = ?1")
                .map_err(|e| format!("查询应用失败: {e}"))?;
            stmt.query_row(params![app_key], |r| r.get(0))
                .optional()
                .map_err(|e| format!("查询应用失败: {e}"))?
        };
        if let Some(id) = existing {
            self.app_id_cache.insert(app_key.to_string(), id);
            return Ok(id);
        }
        {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "INSERT INTO apps (app_key, display_name, category, icon_hash, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|e| format!("插入应用失败: {e}"))?;
            stmt.execute(params![app_key, display_name, category, icon_hash, now_ts])
                .map_err(|e| format!("插入应用失败: {e}"))?;
        }
        let id = self.conn.last_insert_rowid();
        self.app_id_cache.insert(app_key.to_string(), id);
        Ok(id)
    }

    pub fn get_app(&self, app_id: i64) -> Result<Option<AppRecord>, String> {
        self.conn
            .query_row(
                "SELECT id, app_key, display_name, category, icon_hash FROM apps WHERE id = ?1",
                params![app_id],
                |r| {
                    Ok(AppRecord {
                        id: r.get(0)?,
                        app_key: r.get(1)?,
                        display_name: r.get(2)?,
                        category: r.get(3)?,
                        icon_hash: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("读取应用记录失败: {e}"))
    }

    pub fn set_app_icon_hash(&self, app_id: i64, icon_hash: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE apps SET icon_hash = ?1 WHERE id = ?2",
                params![icon_hash, app_id],
            )
            .map_err(|e| format!("更新应用图标哈希失败: {e}"))?;
        Ok(())
    }

    pub fn flush_batch(&mut self, batch: &FlushBatch) -> Result<(), String> {
        if batch.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启批写事务失败: {e}"))?;

        {
            let mut stmt_1m = tx
                .prepare_cached(
                    "INSERT INTO traffic_1m (bucket_ts, app_id, route_type, up_bytes, down_bytes, conn_count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(bucket_ts, app_id, route_type) DO UPDATE SET
                        up_bytes = up_bytes + excluded.up_bytes,
                        down_bytes = down_bytes + excluded.down_bytes,
                        conn_count = conn_count + excluded.conn_count",
                )
                .map_err(|e| format!("准备 traffic_1m 语句失败: {e}"))?;
            let mut stmt_1h = tx
                .prepare_cached(
                    "INSERT INTO traffic_1h (bucket_ts, app_id, route_type, proxy_node, up_bytes, down_bytes, conn_count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(bucket_ts, app_id, route_type, proxy_node) DO UPDATE SET
                        up_bytes = up_bytes + excluded.up_bytes,
                        down_bytes = down_bytes + excluded.down_bytes,
                        conn_count = conn_count + excluded.conn_count",
                )
                .map_err(|e| format!("准备 traffic_1h 语句失败: {e}"))?;
            let mut stmt_1d = tx
                .prepare_cached(
                    "INSERT INTO traffic_1d (day, app_id, route_type, proxy_group, up_bytes, down_bytes, conn_count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(day, app_id, route_type, proxy_group) DO UPDATE SET
                        up_bytes = up_bytes + excluded.up_bytes,
                        down_bytes = down_bytes + excluded.down_bytes,
                        conn_count = conn_count + excluded.conn_count",
                )
                .map_err(|e| format!("准备 traffic_1d 语句失败: {e}"))?;

            // Pre-aggregate per table primary key to eliminate redundant ON CONFLICT updates
            // when an app uses multiple nodes/groups within the same minute/hour/day bucket.
            type AggCounts = (i64, i64, i64);
            type Key1m = (i64, i64, i32);
            type Key1h<'a> = (i64, i64, i32, &'a str);
            type Key1d<'a> = (i32, i64, i32, &'a str);
            let mut agg_1m: HashMap<Key1m, AggCounts> = HashMap::with_capacity(batch.apps.len());
            let mut agg_1h: HashMap<Key1h<'_>, AggCounts> =
                HashMap::with_capacity(batch.apps.len());
            let mut agg_1d: HashMap<Key1d<'_>, AggCounts> =
                HashMap::with_capacity(batch.apps.len());

            for (key, delta) in &batch.apps {
                if delta.up_bytes == 0 && delta.down_bytes == 0 && delta.conn_count == 0 {
                    continue;
                }
                let hour_ts = floor_hour(key.bucket_ts);
                let up = delta.up_bytes as i64;
                let down = delta.down_bytes as i64;
                let conns = delta.conn_count as i64;

                let e1m = agg_1m
                    .entry((key.bucket_ts, key.app_id, key.route_type))
                    .or_insert((0, 0, 0));
                e1m.0 = e1m.0.saturating_add(up);
                e1m.1 = e1m.1.saturating_add(down);
                e1m.2 = e1m.2.saturating_add(conns);

                let e1h = agg_1h
                    .entry((hour_ts, key.app_id, key.route_type, key.proxy_node.as_str()))
                    .or_insert((0, 0, 0));
                e1h.0 = e1h.0.saturating_add(up);
                e1h.1 = e1h.1.saturating_add(down);
                e1h.2 = e1h.2.saturating_add(conns);

                let e1d = agg_1d
                    .entry((key.day, key.app_id, key.route_type, key.proxy_group.as_str()))
                    .or_insert((0, 0, 0));
                e1d.0 = e1d.0.saturating_add(up);
                e1d.1 = e1d.1.saturating_add(down);
                e1d.2 = e1d.2.saturating_add(conns);
            }

            for ((bucket_ts, app_id, route_type), (up, down, conns)) in agg_1m {
                stmt_1m
                    .execute(params![bucket_ts, app_id, route_type, up, down, conns])
                    .map_err(|e| format!("写入 traffic_1m 失败: {e}"))?;
            }
            for ((hour_ts, app_id, route_type, proxy_node), (up, down, conns)) in agg_1h {
                stmt_1h
                    .execute(params![
                        hour_ts, app_id, route_type, proxy_node, up, down, conns
                    ])
                    .map_err(|e| format!("写入 traffic_1h 失败: {e}"))?;
            }
            for ((day, app_id, route_type, proxy_group), (up, down, conns)) in agg_1d {
                stmt_1d
                    .execute(params![
                        day,
                        app_id,
                        route_type,
                        proxy_group,
                        up,
                        down,
                        conns
                    ])
                    .map_err(|e| format!("写入 traffic_1d 失败: {e}"))?;
            }
        }

        {
            let mut stmt_host = tx
                .prepare_cached(
                    "INSERT INTO app_host_1h (bucket_ts, app_id, host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(bucket_ts, app_id, host, route_type, proxy_node, sub_process) DO UPDATE SET
                        rule = CASE WHEN excluded.rule <> '' THEN excluded.rule ELSE rule END,
                        up_bytes = up_bytes + excluded.up_bytes,
                        down_bytes = down_bytes + excluded.down_bytes,
                        conn_count = conn_count + excluded.conn_count",
                )
                .map_err(|e| format!("准备 app_host_1h 语句失败: {e}"))?;

            for (key, delta) in &batch.hosts {
                if delta.up_bytes == 0 && delta.down_bytes == 0 && delta.conn_count == 0 {
                    continue;
                }
                stmt_host
                    .execute(params![
                        key.bucket_ts,
                        key.app_id,
                        &key.host,
                        key.route_type,
                        &key.proxy_node,
                        &key.rule,
                        &key.sub_process,
                        delta.up_bytes as i64,
                        delta.down_bytes as i64,
                        delta.conn_count as i64,
                    ])
                    .map_err(|e| format!("写入 app_host_1h 失败: {e}"))?;
            }
        }

        tx.commit().map_err(|e| format!("提交批写事务失败: {e}"))?;
        Ok(())
    }

    /// Atomic hourly maintenance:
    /// 1. Rolls up `app_host_1h` rows older than `RETENTION_HOST_1H_HOURS` into `app_host_1d` and deletes rolled rows.
    /// 2. Prunes `traffic_1m`, `traffic_1h`, and `app_host_1d` beyond locked retention windows.
    /// 3. Runs incremental vacuum to keep disk usage compact.
    pub fn run_maintenance(&mut self, now_ts: i64) -> Result<(), String> {
        let host_1h_cutoff = floor_hour(now_ts.saturating_sub(RETENTION_HOST_1H_HOURS * 3600));
        let m1_cutoff = floor_minute(now_ts.saturating_sub(RETENTION_1M_HOURS * 3600));
        let h1_cutoff = floor_hour(now_ts.saturating_sub(RETENTION_1H_DAYS * 86_400));
        let host_1d_cutoff = day_int_days_ago(now_ts, RETENTION_HOST_1D_DAYS);

        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("开启维护事务失败: {e}"))?;

        // Roll up aged app_host_1h rows directly inside SQLite per distinct hour bucket,
        // computing `local_day_int` once per hour instead of loading every row into Rust RAM.
        let aged_hours: Vec<i64> = {
            let mut stmt = tx
                .prepare_cached("SELECT DISTINCT bucket_ts FROM app_host_1h WHERE bucket_ts < ?1")
                .map_err(|e| format!("查询待滚存小时桶失败: {e}"))?;
            let rows = stmt
                .query_map(params![host_1h_cutoff], |r| r.get::<_, i64>(0))
                .map_err(|e| format!("遍历待滚存小时桶失败: {e}"))?;
            let mut hrs = Vec::new();
            for row in rows {
                hrs.push(row.map_err(|e| format!("读取待滚存小时桶失败: {e}"))?);
            }
            hrs
        };

        if !aged_hours.is_empty() {
            let mut rollup_stmt = tx
                .prepare_cached(
                    "INSERT INTO app_host_1d (day, app_id, host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count)
                     SELECT ?1, app_id, host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count
                     FROM app_host_1h
                     WHERE bucket_ts = ?2
                     ON CONFLICT(day, app_id, host, route_type, proxy_node, sub_process) DO UPDATE SET
                        rule = CASE WHEN excluded.rule <> '' THEN excluded.rule ELSE rule END,
                        up_bytes = up_bytes + excluded.up_bytes,
                        down_bytes = down_bytes + excluded.down_bytes,
                        conn_count = conn_count + excluded.conn_count",
                )
                .map_err(|e| format!("准备 app_host_1d 滚存语句失败: {e}"))?;
            for bts in aged_hours {
                let day = local_day_int(bts);
                rollup_stmt
                    .execute(params![day, bts])
                    .map_err(|e| format!("执行 app_host_1d 滚存失败: {e}"))?;
            }
            drop(rollup_stmt);

            tx.execute(
                "DELETE FROM app_host_1h WHERE bucket_ts < ?1",
                params![host_1h_cutoff],
            )
            .map_err(|e| format!("清理已滚存 app_host_1h 失败: {e}"))?;
        }

        tx.execute(
            "DELETE FROM traffic_1m WHERE bucket_ts < ?1",
            params![m1_cutoff],
        )
        .map_err(|e| format!("清理过期 traffic_1m 失败: {e}"))?;
        tx.execute(
            "DELETE FROM traffic_1h WHERE bucket_ts < ?1",
            params![h1_cutoff],
        )
        .map_err(|e| format!("清理过期 traffic_1h 失败: {e}"))?;
        tx.execute(
            "DELETE FROM app_host_1d WHERE day < ?1",
            params![host_1d_cutoff],
        )
        .map_err(|e| format!("清理过期 app_host_1d 失败: {e}"))?;

        tx.commit().map_err(|e| format!("提交维护事务失败: {e}"))?;
        let _ = self
            .conn
            .execute_batch("PRAGMA incremental_vacuum(64); PRAGMA shrink_memory;");
        Ok(())
    }

    pub fn query_timeline(
        &self,
        range: TimeRange,
        route_filter: RouteFilter,
        app_id_filter: Option<i64>,
        now_ts: i64,
    ) -> Result<TimelineData, String> {
        let gran = range.granularity();
        let route_eq = route_filter.to_route_type();
        let mut map: BTreeMap<i64, (u64, u64)> = BTreeMap::new();

        let (start, end, table, col) = match gran {
            BucketGranularity::Minute => {
                let end_ts = floor_minute(now_ts);
                let start_ts = end_ts.saturating_sub(59 * 60);
                for i in 0..60 {
                    map.insert(start_ts + i * 60, (0, 0));
                }
                (start_ts, end_ts, "traffic_1m", "bucket_ts")
            }
            BucketGranularity::Hour => {
                let end_ts = floor_hour(now_ts);
                let hours = if matches!(range, TimeRange::Today) {
                    24_i64
                } else {
                    24 * 7
                };
                let start_ts = end_ts.saturating_sub((hours - 1) * 3600);
                for i in 0..hours {
                    map.insert(start_ts + i * 3600, (0, 0));
                }
                (start_ts, end_ts, "traffic_1h", "bucket_ts")
            }
            BucketGranularity::Day => {
                let end_day = local_day_int(now_ts) as i64;
                let start_day = day_int_days_ago(now_ts, 29) as i64;
                for i in (0..30).rev() {
                    let day = day_int_days_ago(now_ts, i) as i64;
                    map.insert(day, (0, 0));
                }
                (start_day, end_day, "traffic_1d", "day")
            }
        };

        // Use static SQL branches with `prepare_cached` so SQLite engages `(app_id, bucket_ts/day)`
        // secondary indexes directly when `app_id_filter` is present.
        let collect_row = |r: &rusqlite::Row<'_>| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?.max(0) as u64,
                r.get::<_, i64>(2)?.max(0) as u64,
            ))
        };

        match (app_id_filter, route_eq) {
            (Some(app_id), Some(rt)) => {
                let sql = format!(
                    "SELECT {col}, SUM(up_bytes), SUM(down_bytes)
                     FROM {table}
                     WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3 AND route_type = ?4
                     GROUP BY {col}"
                );
                let mut stmt = self
                    .conn
                    .prepare_cached(&sql)
                    .map_err(|e| format!("准备趋势查询失败: {e}"))?;
                let rows = stmt
                    .query_map(params![app_id, start, end, rt], collect_row)
                    .map_err(|e| format!("执行趋势查询失败: {e}"))?;
                for (k, u, d) in rows.flatten() {
                    map.insert(k, (u, d));
                }
            }
            (Some(app_id), None) => {
                let sql = format!(
                    "SELECT {col}, SUM(up_bytes), SUM(down_bytes)
                     FROM {table}
                     WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3
                     GROUP BY {col}"
                );
                let mut stmt = self
                    .conn
                    .prepare_cached(&sql)
                    .map_err(|e| format!("准备趋势查询失败: {e}"))?;
                let rows = stmt
                    .query_map(params![app_id, start, end], collect_row)
                    .map_err(|e| format!("执行趋势查询失败: {e}"))?;
                for (k, u, d) in rows.flatten() {
                    map.insert(k, (u, d));
                }
            }
            (None, Some(rt)) => {
                let sql = format!(
                    "SELECT {col}, SUM(up_bytes), SUM(down_bytes)
                     FROM {table}
                     WHERE {col} >= ?1 AND {col} <= ?2 AND route_type = ?3
                     GROUP BY {col}"
                );
                let mut stmt = self
                    .conn
                    .prepare_cached(&sql)
                    .map_err(|e| format!("准备趋势查询失败: {e}"))?;
                let rows = stmt
                    .query_map(params![start, end, rt], collect_row)
                    .map_err(|e| format!("执行趋势查询失败: {e}"))?;
                for (k, u, d) in rows.flatten() {
                    map.insert(k, (u, d));
                }
            }
            (None, None) => {
                let sql = format!(
                    "SELECT {col}, SUM(up_bytes), SUM(down_bytes)
                     FROM {table}
                     WHERE {col} >= ?1 AND {col} <= ?2
                     GROUP BY {col}"
                );
                let mut stmt = self
                    .conn
                    .prepare_cached(&sql)
                    .map_err(|e| format!("准备趋势查询失败: {e}"))?;
                let rows = stmt
                    .query_map(params![start, end], collect_row)
                    .map_err(|e| format!("执行趋势查询失败: {e}"))?;
                for (k, u, d) in rows.flatten() {
                    map.insert(k, (u, d));
                }
            }
        }

        let mut total_up = 0_u64;
        let mut total_down = 0_u64;
        let points = map
            .into_iter()
            .map(|(key, (up, down))| {
                total_up = total_up.saturating_add(up);
                total_down = total_down.saturating_add(down);
                TimelinePoint {
                    key,
                    up_bytes: up,
                    down_bytes: down,
                }
            })
            .collect();

        Ok(TimelineData {
            granularity: Some(gran),
            points,
            total_up,
            total_down,
        })
    }

    pub fn query_app_ranking(
        &self,
        range: TimeRange,
        route_filter: RouteFilter,
        selected_bucket: Option<i64>,
        now_ts: i64,
    ) -> Result<Vec<AppRankingRow>, String> {
        let route_eq = route_filter.to_route_type();
        let (table, col, start, end) = match range.granularity() {
            BucketGranularity::Minute => {
                if let Some(b) = selected_bucket {
                    ("traffic_1m", "bucket_ts", b, b)
                } else {
                    let end_ts = floor_minute(now_ts);
                    ("traffic_1m", "bucket_ts", end_ts - 59 * 60, end_ts)
                }
            }
            BucketGranularity::Hour => {
                if let Some(b) = selected_bucket {
                    ("traffic_1h", "bucket_ts", b, b)
                } else {
                    let end_ts = floor_hour(now_ts);
                    let hours = if matches!(range, TimeRange::Today) {
                        24_i64
                    } else {
                        24 * 7
                    };
                    (
                        "traffic_1h",
                        "bucket_ts",
                        end_ts - (hours - 1) * 3600,
                        end_ts,
                    )
                }
            }
            BucketGranularity::Day => {
                if let Some(b) = selected_bucket {
                    ("traffic_1d", "day", b, b)
                } else {
                    let end_day = local_day_int(now_ts) as i64;
                    let start_day = day_int_days_ago(now_ts, 29) as i64;
                    ("traffic_1d", "day", start_day, end_day)
                }
            }
        };

        let map_row = |r: &rusqlite::Row<'_>| {
            Ok(AppRankingRow {
                app_id: r.get(0)?,
                app_key: r.get(1)?,
                display_name: r.get(2)?,
                category: r.get(3)?,
                icon_hash: r.get(4)?,
                up_bytes: r.get::<_, i64>(5)?.max(0) as u64,
                down_bytes: r.get::<_, i64>(6)?.max(0) as u64,
                proxy_bytes: r.get::<_, i64>(7)?.max(0) as u64,
                direct_bytes: r.get::<_, i64>(8)?.max(0) as u64,
                conn_count: r.get::<_, i64>(9)?.max(0) as u64,
            })
        };

        let mut rows: Vec<AppRankingRow> = if let Some(rt) = route_eq {
            let sql = format!(
                "SELECT
                    a.id,
                    a.app_key,
                    a.display_name,
                    a.category,
                    a.icon_hash,
                    COALESCE(SUM(CASE WHEN t.route_type = ?3 THEN t.up_bytes ELSE 0 END), 0) AS up_b,
                    COALESCE(SUM(CASE WHEN t.route_type = ?3 THEN t.down_bytes ELSE 0 END), 0) AS down_b,
                    COALESCE(SUM(CASE WHEN t.route_type = 1 THEN t.up_bytes + t.down_bytes ELSE 0 END), 0) AS proxy_b,
                    COALESCE(SUM(CASE WHEN t.route_type = 0 THEN t.up_bytes + t.down_bytes ELSE 0 END), 0) AS direct_b,
                    COALESCE(SUM(CASE WHEN t.route_type = ?3 THEN t.conn_count ELSE 0 END), 0) AS conns
                 FROM {table} t
                 JOIN apps a ON a.id = t.app_id
                 WHERE t.{col} >= ?1 AND t.{col} <= ?2
                 GROUP BY a.id
                 HAVING up_b > 0 OR down_b > 0"
            );
            let mut stmt = self
                .conn
                .prepare_cached(&sql)
                .map_err(|e| format!("准备应用排行查询失败: {e}"))?;
            let mapped = stmt
                .query_map(params![start, end, rt], map_row)
                .map_err(|e| format!("执行应用排行查询失败: {e}"))?;
            mapped.filter_map(Result::ok).collect()
        } else {
            let sql = format!(
                "SELECT
                    a.id,
                    a.app_key,
                    a.display_name,
                    a.category,
                    a.icon_hash,
                    COALESCE(SUM(t.up_bytes), 0) AS up_b,
                    COALESCE(SUM(t.down_bytes), 0) AS down_b,
                    COALESCE(SUM(CASE WHEN t.route_type = 1 THEN t.up_bytes + t.down_bytes ELSE 0 END), 0) AS proxy_b,
                    COALESCE(SUM(CASE WHEN t.route_type = 0 THEN t.up_bytes + t.down_bytes ELSE 0 END), 0) AS direct_b,
                    COALESCE(SUM(t.conn_count), 0) AS conns
                 FROM {table} t
                 JOIN apps a ON a.id = t.app_id
                 WHERE t.{col} >= ?1 AND t.{col} <= ?2
                 GROUP BY a.id
                 HAVING up_b > 0 OR down_b > 0"
            );
            let mut stmt = self
                .conn
                .prepare_cached(&sql)
                .map_err(|e| format!("准备应用排行查询失败: {e}"))?;
            let mapped = stmt
                .query_map(params![start, end], map_row)
                .map_err(|e| format!("执行应用排行查询失败: {e}"))?;
            mapped.filter_map(Result::ok).collect()
        };

        // Keep attributed apps sorted by total desc; pin unattributed fallback row at the bottom.
        rows.sort_by(|a, b| match (a.is_unattributed(), b.is_unattributed()) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => b
                .total_bytes()
                .cmp(&a.total_bytes())
                .then_with(|| a.display_name.cmp(&b.display_name)),
        });
        Ok(rows)
    }

    pub fn query_app_detail(
        &self,
        app_id: i64,
        range: TimeRange,
        route_filter: RouteFilter,
        selected_bucket: Option<i64>,
        now_ts: i64,
    ) -> Result<AppDetailData, String> {
        let route_eq = route_filter.to_route_type();

        let end_h = floor_hour(now_ts);
        let (host_1h_range, host_1d_range, fallback_1d_only_if_empty) = match range {
            TimeRange::Hour1 => {
                if let Some(b) = selected_bucket {
                    let h = floor_hour(b);
                    (Some((h, h)), None, false)
                } else {
                    let start_min = floor_minute(now_ts).saturating_sub(59 * 60);
                    (Some((floor_hour(start_min), end_h)), None, false)
                }
            }
            TimeRange::Today => {
                if let Some(b) = selected_bucket {
                    (Some((b, b)), None, false)
                } else {
                    (Some((end_h - 23 * 3600, end_h)), None, false)
                }
            }
            TimeRange::Days7 => {
                if let Some(b) = selected_bucket {
                    let d = local_day_int(b);
                    (Some((b, b)), Some((d, d)), true)
                } else {
                    let s = end_h - (24 * 7 - 1) * 3600;
                    (
                        Some((s, end_h)),
                        Some((day_int_days_ago(now_ts, 6), local_day_int(now_ts))),
                        false,
                    )
                }
            }
            TimeRange::Days30 => {
                if let Some(day) = selected_bucket {
                    let d = day as i32;
                    let recent_start =
                        end_h.saturating_sub((RETENTION_HOST_1H_HOURS + 24) * 3600);
                    // Resolve exact hour bounds for local calendar day `d` within recent 1h retention
                    // so historical days skip scanning `app_host_1h` entirely.
                    let mut min_h: Option<i64> = None;
                    let mut max_h: Option<i64> = None;
                    let mut h = recent_start;
                    while h <= end_h {
                        if local_day_int(h) == d {
                            min_h.get_or_insert(h);
                            max_h = Some(h);
                        }
                        h += 3600;
                    }
                    let h_range = min_h.zip(max_h);
                    (h_range, Some((d, d)), false)
                } else {
                    let s = end_h.saturating_sub((24 * 30 - 1) * 3600);
                    (
                        Some((s, end_h)),
                        Some((day_int_days_ago(now_ts, 29), local_day_int(now_ts))),
                        false,
                    )
                }
            }
        };

        let rows = match (host_1h_range, host_1d_range) {
            (Some((s_h, e_h)), None) => self.query_hosts_single_table(
                "app_host_1h",
                "bucket_ts",
                app_id,
                s_h,
                e_h,
                route_eq,
            )?,
            (None, Some((s_d, e_d))) => self.query_hosts_single_table(
                "app_host_1d",
                "day",
                app_id,
                s_d as i64,
                e_d as i64,
                route_eq,
            )?,
            (Some((s_h, e_h)), Some((s_d, e_d))) if fallback_1d_only_if_empty => {
                let res_1h = self.query_hosts_single_table(
                    "app_host_1h",
                    "bucket_ts",
                    app_id,
                    s_h,
                    e_h,
                    route_eq,
                )?;
                if !res_1h.hosts.is_empty() {
                    res_1h
                } else {
                    self.query_hosts_single_table(
                        "app_host_1d",
                        "day",
                        app_id,
                        s_d as i64,
                        e_d as i64,
                        route_eq,
                    )?
                }
            }
            (Some((s_h, e_h)), Some((s_d, e_d))) => {
                self.query_hosts_union(app_id, s_h, e_h, s_d, e_d, route_eq)?
            }
            (None, None) => AppDetailRows::default(),
        };

        Ok(AppDetailData {
            app_id,
            hosts: rows.hosts,
            sub_processes: rows.sub_processes,
            route_breakdown: rows.route_breakdown,
        })
    }

    fn query_hosts_single_table(
        &self,
        table: &str,
        col: &str,
        app_id: i64,
        start: i64,
        end: i64,
        route_eq: Option<i32>,
    ) -> Result<AppDetailRows, String> {
        if let Some(rt) = route_eq {
            let host_sql = format!(
                "SELECT host, route_type, proxy_node, MAX(rule), sub_process,
                        SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM {table}
                 WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3 AND route_type = ?4
                 GROUP BY host, route_type, proxy_node, sub_process
                 ORDER BY (u + d) DESC
                 LIMIT 200"
            );
            let mut h_stmt = self
                .conn
                .prepare_cached(&host_sql)
                .map_err(|e| format!("查询域名明细失败: {e}"))?;
            let hosts = h_stmt
                .query_map(params![app_id, start, end, rt], map_host_detail_row)
                .map_err(|e| format!("读取域名明细失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let sub_sql = format!(
                "SELECT sub_process, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM {table}
                 WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3 AND route_type = ?4
                 GROUP BY sub_process
                 ORDER BY (u + d) DESC"
            );
            let mut s_stmt = self
                .conn
                .prepare_cached(&sub_sql)
                .map_err(|e| format!("查询子进程汇总失败: {e}"))?;
            let sub_processes = s_stmt
                .query_map(params![app_id, start, end, rt], map_sub_process_row)
                .map_err(|e| format!("读取子进程汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let route_sql = format!(
                "SELECT route_type, proxy_node, rule, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM {table}
                 WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3 AND route_type = ?4
                 GROUP BY route_type, proxy_node, rule
                 ORDER BY (u + d) DESC"
            );
            let mut r_stmt = self
                .conn
                .prepare_cached(&route_sql)
                .map_err(|e| format!("查询节点规则汇总失败: {e}"))?;
            let route_breakdown = r_stmt
                .query_map(params![app_id, start, end, rt], map_route_breakdown_row)
                .map_err(|e| format!("读取节点规则汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            Ok(AppDetailRows {
                hosts,
                sub_processes,
                route_breakdown,
            })
        } else {
            let host_sql = format!(
                "SELECT host, route_type, proxy_node, MAX(rule), sub_process,
                        SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM {table}
                 WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3
                 GROUP BY host, route_type, proxy_node, sub_process
                 ORDER BY (u + d) DESC
                 LIMIT 200"
            );
            let mut h_stmt = self
                .conn
                .prepare_cached(&host_sql)
                .map_err(|e| format!("查询域名明细失败: {e}"))?;
            let hosts = h_stmt
                .query_map(params![app_id, start, end], map_host_detail_row)
                .map_err(|e| format!("读取域名明细失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let sub_sql = format!(
                "SELECT sub_process, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM {table}
                 WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3
                 GROUP BY sub_process
                 ORDER BY (u + d) DESC"
            );
            let mut s_stmt = self
                .conn
                .prepare_cached(&sub_sql)
                .map_err(|e| format!("查询子进程汇总失败: {e}"))?;
            let sub_processes = s_stmt
                .query_map(params![app_id, start, end], map_sub_process_row)
                .map_err(|e| format!("读取子进程汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let route_sql = format!(
                "SELECT route_type, proxy_node, rule, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM {table}
                 WHERE app_id = ?1 AND {col} >= ?2 AND {col} <= ?3
                 GROUP BY route_type, proxy_node, rule
                 ORDER BY (u + d) DESC"
            );
            let mut r_stmt = self
                .conn
                .prepare_cached(&route_sql)
                .map_err(|e| format!("查询节点规则汇总失败: {e}"))?;
            let route_breakdown = r_stmt
                .query_map(params![app_id, start, end], map_route_breakdown_row)
                .map_err(|e| format!("读取节点规则汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            Ok(AppDetailRows {
                hosts,
                sub_processes,
                route_breakdown,
            })
        }
    }

    fn query_hosts_union(
        &self,
        app_id: i64,
        start_h: i64,
        end_h: i64,
        start_d: i32,
        end_d: i32,
        route_eq: Option<i32>,
    ) -> Result<AppDetailRows, String> {
        if let Some(rt) = route_eq {
            let mut h_stmt = self
                .conn
                .prepare_cached(
                    "SELECT host, route_type, proxy_node, MAX(rule), sub_process,
                            SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                     FROM (
                         SELECT host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1h
                         WHERE app_id = ?1 AND bucket_ts >= ?2 AND bucket_ts <= ?3 AND route_type = ?6
                         UNION ALL
                         SELECT host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1d
                         WHERE app_id = ?1 AND day >= ?4 AND day <= ?5 AND route_type = ?6
                     )
                     GROUP BY host, route_type, proxy_node, sub_process
                     ORDER BY (u + d) DESC
                     LIMIT 200",
                )
                .map_err(|e| format!("查询合并域名明细失败: {e}"))?;
            let hosts = h_stmt
                .query_map(
                    params![app_id, start_h, end_h, start_d, end_d, rt],
                    map_host_detail_row,
                )
                .map_err(|e| format!("读取合并域名明细失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let mut s_stmt = self
                .conn
                .prepare_cached(
                    "SELECT sub_process, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                     FROM (
                         SELECT sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1h
                         WHERE app_id = ?1 AND bucket_ts >= ?2 AND bucket_ts <= ?3 AND route_type = ?6
                         UNION ALL
                         SELECT sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1d
                         WHERE app_id = ?1 AND day >= ?4 AND day <= ?5 AND route_type = ?6
                     )
                     GROUP BY sub_process
                     ORDER BY (u + d) DESC",
                )
                .map_err(|e| format!("查询合并子进程汇总失败: {e}"))?;
            let sub_processes = s_stmt
                .query_map(
                    params![app_id, start_h, end_h, start_d, end_d, rt],
                    map_sub_process_row,
                )
                .map_err(|e| format!("读取合并子进程汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let mut r_stmt = self
                .conn
                .prepare_cached(
                    "SELECT route_type, proxy_node, rule, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                     FROM (
                         SELECT route_type, proxy_node, rule, up_bytes, down_bytes, conn_count
                         FROM app_host_1h
                         WHERE app_id = ?1 AND bucket_ts >= ?2 AND bucket_ts <= ?3 AND route_type = ?6
                         UNION ALL
                         SELECT route_type, proxy_node, rule, up_bytes, down_bytes, conn_count
                         FROM app_host_1d
                         WHERE app_id = ?1 AND day >= ?4 AND day <= ?5 AND route_type = ?6
                     )
                     GROUP BY route_type, proxy_node, rule
                     ORDER BY (u + d) DESC",
                )
                .map_err(|e| format!("查询合并节点规则汇总失败: {e}"))?;
            let route_breakdown = r_stmt
                .query_map(
                    params![app_id, start_h, end_h, start_d, end_d, rt],
                    map_route_breakdown_row,
                )
                .map_err(|e| format!("读取合并节点规则汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            Ok(AppDetailRows {
                hosts,
                sub_processes,
                route_breakdown,
            })
        } else {
            let mut h_stmt = self
                .conn
                .prepare_cached(
                    "SELECT host, route_type, proxy_node, MAX(rule), sub_process,
                            SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                     FROM (
                         SELECT host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1h
                         WHERE app_id = ?1 AND bucket_ts >= ?2 AND bucket_ts <= ?3
                         UNION ALL
                         SELECT host, route_type, proxy_node, rule, sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1d
                         WHERE app_id = ?1 AND day >= ?4 AND day <= ?5
                     )
                     GROUP BY host, route_type, proxy_node, sub_process
                     ORDER BY (u + d) DESC
                     LIMIT 200",
                )
                .map_err(|e| format!("查询合并域名明细失败: {e}"))?;
            let hosts = h_stmt
                .query_map(
                    params![app_id, start_h, end_h, start_d, end_d],
                    map_host_detail_row,
                )
                .map_err(|e| format!("读取合并域名明细失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let mut s_stmt = self
                .conn
                .prepare_cached(
                    "SELECT sub_process, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                     FROM (
                         SELECT sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1h
                         WHERE app_id = ?1 AND bucket_ts >= ?2 AND bucket_ts <= ?3
                         UNION ALL
                         SELECT sub_process, up_bytes, down_bytes, conn_count
                         FROM app_host_1d
                         WHERE app_id = ?1 AND day >= ?4 AND day <= ?5
                     )
                     GROUP BY sub_process
                     ORDER BY (u + d) DESC",
                )
                .map_err(|e| format!("查询合并子进程汇总失败: {e}"))?;
            let sub_processes = s_stmt
                .query_map(
                    params![app_id, start_h, end_h, start_d, end_d],
                    map_sub_process_row,
                )
                .map_err(|e| format!("读取合并子进程汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            let mut r_stmt = self
                .conn
                .prepare_cached(
                    "SELECT route_type, proxy_node, rule, SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                     FROM (
                         SELECT route_type, proxy_node, rule, up_bytes, down_bytes, conn_count
                         FROM app_host_1h
                         WHERE app_id = ?1 AND bucket_ts >= ?2 AND bucket_ts <= ?3
                         UNION ALL
                         SELECT route_type, proxy_node, rule, up_bytes, down_bytes, conn_count
                         FROM app_host_1d
                         WHERE app_id = ?1 AND day >= ?4 AND day <= ?5
                     )
                     GROUP BY route_type, proxy_node, rule
                     ORDER BY (u + d) DESC",
                )
                .map_err(|e| format!("查询合并节点规则汇总失败: {e}"))?;
            let route_breakdown = r_stmt
                .query_map(
                    params![app_id, start_h, end_h, start_d, end_d],
                    map_route_breakdown_row,
                )
                .map_err(|e| format!("读取合并节点规则汇总失败: {e}"))?
                .filter_map(Result::ok)
                .collect();

            Ok(AppDetailRows {
                hosts,
                sub_processes,
                route_breakdown,
            })
        }
    }

    /// Read-only aggregate of outbound traffic for custom AI domains across
    /// `app_host_1h` (24h) and `app_host_1d` (30d) inside one consistent read snapshot.
    /// Exact rules take precedence over wildcard (`*.domain`) rules; among wildcards,
    /// the longest suffix wins so every traffic row is counted at most once.
    pub fn query_custom_domain_traffic(
        &self,
        domains: &[CustomAiDomainConfig],
        range: AiTimeRange,
        now_ts: i64,
    ) -> Result<Vec<AiDomainTrafficSummary>, String> {
        let active: Vec<&CustomAiDomainConfig> =
            domains.iter().filter(|d| d.enabled && !d.domain.trim().is_empty()).collect();
        if active.is_empty() {
            return Ok(Vec::new());
        }

        let days = range.lookback_days().min(RETENTION_HOST_1D_DAYS - 1);
        let start_day = day_int_days_ago(now_ts, days);
        let end_day = local_day_int(now_ts);
        let end_h = floor_hour(now_ts);
        let start_h = match range {
            AiTimeRange::Today => end_h.saturating_sub(23 * 3600),
            _ => end_h.saturating_sub((RETENTION_HOST_1H_HOURS + 24) * 3600),
        };

        // Pre-normalize domain patterns once per query.
        let patterns: Vec<(usize, bool, String)> = active
            .iter()
            .enumerate()
            .map(|(idx, cfg)| {
                let raw = cfg.domain.trim().to_ascii_lowercase();
                let no_port = raw.split(':').next().unwrap_or(&raw).trim_end_matches('.');
                if let Some(rest) = no_port.strip_prefix("*.") {
                    (idx, true, rest.to_string())
                } else {
                    (idx, false, no_port.to_string())
                }
            })
            .filter(|(_, _, s)| !s.is_empty())
            .collect();

        let match_domain = |host: &str| -> Option<usize> {
            let h = host.trim().to_ascii_lowercase();
            let h = h.split(':').next().unwrap_or(&h).trim_end_matches('.');
            // Exact match wins unconditionally.
            for &(idx, is_wild, ref pat) in &patterns {
                if !is_wild && h == pat.as_str() {
                    return Some(idx);
                }
            }
            // Longest dot-delimited wildcard suffix (excluding bare root domain).
            let mut best: Option<(usize, usize)> = None;
            for &(idx, is_wild, ref pat) in &patterns {
                if !is_wild || h.len() <= pat.len() + 1 {
                    continue;
                }
                if h.ends_with(pat.as_str())
                    && h.as_bytes().get(h.len() - pat.len() - 1) == Some(&b'.')
                {
                    if best.is_none_or(|(_, len)| pat.len() > len) {
                        best = Some((idx, pat.len()));
                    }
                }
            }
            best.map(|(idx, _)| idx)
        };

        let mut summaries: Vec<AiDomainTrafficSummary> = active
            .iter()
            .map(|cfg| AiDomainTrafficSummary {
                domain_id: cfg.id.clone(),
                domain_pattern: cfg.domain.clone(),
                label: if cfg.label.trim().is_empty() {
                    cfg.domain.clone()
                } else {
                    cfg.label.clone()
                },
                ..Default::default()
            })
            .collect();
        let mut app_maps: Vec<HashMap<i64, AiDomainAppTraffic>> = vec![HashMap::new(); active.len()];

        // Consistent read snapshot across app_host_1h and app_host_1d.
        let mut app_names: HashMap<i64, String> = HashMap::new();
        if let Ok(mut stmt) = self.conn.prepare_cached("SELECT id, display_name FROM apps") {
            if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
                for (id, name) in rows.flatten() {
                    app_names.insert(id, name);
                }
            }
        }

        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT host, app_id, SUM(up_bytes), SUM(down_bytes), SUM(conn_count)
                 FROM (
                     SELECT host, app_id, up_bytes, down_bytes, conn_count
                     FROM app_host_1h
                     WHERE bucket_ts >= ?1 AND bucket_ts <= ?2
                     UNION ALL
                     SELECT host, app_id, up_bytes, down_bytes, conn_count
                     FROM app_host_1d
                     WHERE day >= ?3 AND day <= ?4
                 )
                 GROUP BY host, app_id",
            )
            .map_err(|e| format!("查询自定义域名流量失败: {e}"))?;
        let rows = stmt
            .query_map(params![start_h, end_h, start_day, end_day], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?.max(0) as u64,
                    r.get::<_, i64>(3)?.max(0) as u64,
                    r.get::<_, i64>(4)?.max(0) as u64,
                ))
            })
            .map_err(|e| format!("读取自定义域名流量失败: {e}"))?;

        for row in rows.flatten() {
            let (host, app_id, up, down, conns) = row;
            let Some(idx) = match_domain(&host) else {
                continue;
            };
            summaries[idx].up_bytes = summaries[idx].up_bytes.saturating_add(up);
            summaries[idx].down_bytes = summaries[idx].down_bytes.saturating_add(down);
            summaries[idx].conn_count = summaries[idx].conn_count.saturating_add(conns);
            let entry = app_maps[idx].entry(app_id).or_insert_with(|| AiDomainAppTraffic {
                app_id,
                display_name: app_names
                    .get(&app_id)
                    .cloned()
                    .unwrap_or_else(|| UNATTRIBUTED_DISPLAY_NAME.to_string()),
                ..Default::default()
            });
            entry.up_bytes = entry.up_bytes.saturating_add(up);
            entry.down_bytes = entry.down_bytes.saturating_add(down);
            entry.conn_count = entry.conn_count.saturating_add(conns);
        }

        for (summary, map) in summaries.iter_mut().zip(app_maps.into_iter()) {
            let mut apps: Vec<AiDomainAppTraffic> = map.into_values().collect();
            apps.sort_by(|a, b| (b.up_bytes + b.down_bytes).cmp(&(a.up_bytes + a.down_bytes)));
            summary.apps = apps;
        }
        Ok(summaries)
    }

    pub fn clear_traffic_history(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "BEGIN IMMEDIATE;
                 DELETE FROM traffic_1m;
                 DELETE FROM traffic_1h;
                 DELETE FROM traffic_1d;
                 DELETE FROM app_host_1h;
                 DELETE FROM app_host_1d;
                 DELETE FROM apps WHERE id <> 0;
                 COMMIT;
                 VACUUM;",
            )
            .map_err(|e| format!("清空流量历史失败: {e}"))?;
        self.preload_app_cache()?;
        Ok(())
    }

    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }
}

#[derive(Default)]
struct AppDetailRows {
    hosts: Vec<HostDetailRow>,
    sub_processes: Vec<SubProcessRow>,
    route_breakdown: Vec<RouteBreakdownRow>,
}

fn map_host_detail_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<HostDetailRow> {
    Ok(HostDetailRow {
        host: r.get(0)?,
        route_type: r.get(1)?,
        proxy_node: r.get(2)?,
        rule: r.get(3)?,
        sub_process: r.get(4)?,
        up_bytes: r.get::<_, i64>(5)?.max(0) as u64,
        down_bytes: r.get::<_, i64>(6)?.max(0) as u64,
        conn_count: r.get::<_, i64>(7)?.max(0) as u64,
    })
}

fn map_sub_process_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SubProcessRow> {
    Ok(SubProcessRow {
        sub_process: r.get(0)?,
        up_bytes: r.get::<_, i64>(1)?.max(0) as u64,
        down_bytes: r.get::<_, i64>(2)?.max(0) as u64,
        conn_count: r.get::<_, i64>(3)?.max(0) as u64,
    })
}

fn map_route_breakdown_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RouteBreakdownRow> {
    Ok(RouteBreakdownRow {
        route_type: r.get(0)?,
        proxy_node: r.get(1)?,
        rule: r.get(2)?,
        up_bytes: r.get::<_, i64>(3)?.max(0) as u64,
        down_bytes: r.get::<_, i64>(4)?.max(0) as u64,
        conn_count: r.get::<_, i64>(5)?.max(0) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cicada-db-test-{}-{}-{}",
            name,
            std::process::id(),
            crate::contracts::now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("traffic.db")
    }

    #[test]
    fn schema_rollup_and_queries_work() {
        let db_path = temp_db_path("rollup");
        let mut db = TrafficDb::open_path(&db_path).expect("open db");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&db_path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let now = floor_hour(1_767_100_000);
        let old_hour = now - 30 * 3600;
        let chrome_id = db
            .ensure_app(
                "/Applications/Google Chrome.app",
                "Google Chrome",
                "app",
                None,
                now,
            )
            .expect("ensure app");
        assert!(chrome_id > 0);

        let mut batch = FlushBatch::default();
        batch.apps.insert(
            AppTrafficKey {
                bucket_ts: floor_minute(now),
                day: local_day_int(now),
                app_id: chrome_id,
                route_type: 1,
                proxy_node: "HK-01".to_string(),
                proxy_group: "Proxy".to_string(),
            },
            AppTrafficDelta {
                up_bytes: 100,
                down_bytes: 900,
                conn_count: 2,
            },
        );
        batch.apps.insert(
            AppTrafficKey {
                bucket_ts: floor_minute(now),
                day: local_day_int(now),
                app_id: UNATTRIBUTED_APP_ID,
                route_type: 1,
                proxy_node: String::new(),
                proxy_group: String::new(),
            },
            AppTrafficDelta {
                up_bytes: 10,
                down_bytes: 40,
                conn_count: 1,
            },
        );
        batch.hosts.insert(
            HostTrafficKey {
                bucket_ts: old_hour,
                app_id: chrome_id,
                host: "example.com".to_string(),
                route_type: 1,
                proxy_node: "HK-01".to_string(),
                rule: "DOMAIN-SUFFIX".to_string(),
                sub_process: "Google Chrome Helper".to_string(),
            },
            HostTrafficDelta {
                up_bytes: 50,
                down_bytes: 450,
                conn_count: 3,
            },
        );
        batch.hosts.insert(
            HostTrafficKey {
                bucket_ts: now,
                app_id: chrome_id,
                host: "recent.example".to_string(),
                route_type: 1,
                proxy_node: "HK-01".to_string(),
                rule: "DOMAIN".to_string(),
                sub_process: "Google Chrome".to_string(),
            },
            HostTrafficDelta {
                up_bytes: 20,
                down_bytes: 80,
                conn_count: 1,
            },
        );

        db.flush_batch(&batch).expect("flush batch");
        db.run_maintenance(now).expect("maintenance");

        let count_1h: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM app_host_1h", [], |r| r.get(0))
            .expect("count 1h");
        let count_1d: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM app_host_1d", [], |r| r.get(0))
            .expect("count 1d");
        assert_eq!(count_1h, 1, "recent hour row kept in app_host_1h");
        assert_eq!(count_1d, 1, "aged row rolled up to app_host_1d");

        let ranking = db
            .query_app_ranking(TimeRange::Hour1, RouteFilter::All, None, now)
            .expect("ranking");
        assert_eq!(ranking.len(), 2);
        assert_eq!(ranking[0].app_id, chrome_id);
        assert!(ranking[1].is_unattributed(), "fallback row pinned last");

        let detail = db
            .query_app_detail(chrome_id, TimeRange::Days7, RouteFilter::Proxy, None, now)
            .expect("detail");
        assert_eq!(detail.hosts.len(), 2);
        assert_eq!(detail.hosts[0].host, "example.com");
        assert_eq!(detail.route_breakdown.len(), 2);
        assert_eq!(detail.route_breakdown[0].proxy_node, "HK-01");
        assert_eq!(detail.route_breakdown[0].rule, "DOMAIN-SUFFIX");
        assert_eq!(detail.route_breakdown[0].total_bytes(), 500);

        // 30d without selected bucket must include both rolled-up (app_host_1d) and recent (app_host_1h) hosts.
        let detail_30d = db
            .query_app_detail(chrome_id, TimeRange::Days30, RouteFilter::Proxy, None, now)
            .expect("detail 30d");
        assert_eq!(detail_30d.hosts.len(), 2);
        assert_eq!(detail_30d.route_breakdown.len(), 2);

        // 30d with a historical day selected must NOT leak today's app_host_1h rows.
        let old_day = local_day_int(old_hour) as i64;
        if old_day != local_day_int(now) as i64 {
            let detail_old_day = db
                .query_app_detail(
                    chrome_id,
                    TimeRange::Days30,
                    RouteFilter::Proxy,
                    Some(old_day),
                    now,
                )
                .expect("detail old day");
            assert_eq!(detail_old_day.hosts.len(), 1);
            assert_eq!(detail_old_day.hosts[0].host, "example.com");
        }

        // Hour1 spanning across an hour boundary (e.g. now + 5m) must still see hosts from previous hour.
        let cross_now = now + 5 * 60;
        let detail_1h = db
            .query_app_detail(
                chrome_id,
                TimeRange::Hour1,
                RouteFilter::Proxy,
                None,
                cross_now,
            )
            .expect("detail 1h cross-hour");
        assert_eq!(detail_1h.hosts.len(), 1);
        assert_eq!(detail_1h.hosts[0].host, "recent.example");

        db.clear_traffic_history().expect("clear");
        let after = db
            .query_app_ranking(TimeRange::Days30, RouteFilter::All, None, now)
            .expect("after clear");
        assert!(after.is_empty());

        // Verify SQLite uses covering/secondary app indexes rather than scanning all apps.
        let plan_tl: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT bucket_ts, SUM(up_bytes), SUM(down_bytes)
                 FROM traffic_1h
                 WHERE app_id = 1 AND bucket_ts >= 100 AND bucket_ts <= 200
                 GROUP BY bucket_ts",
                [],
                |r| r.get(3),
            )
            .expect("explain timeline");
        assert!(
            plan_tl.contains("idx_traffic_1h_app"),
            "expected idx_traffic_1h_app in query plan, got: {plan_tl}"
        );

        let plan_host: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT host, route_type, proxy_node, MAX(rule), sub_process,
                        SUM(up_bytes) AS u, SUM(down_bytes) AS d, SUM(conn_count)
                 FROM app_host_1h
                 WHERE app_id = 1 AND bucket_ts >= 100 AND bucket_ts <= 200 AND route_type = 1
                 GROUP BY host, route_type, proxy_node, sub_process
                 ORDER BY (u + d) DESC
                 LIMIT 200",
                [],
                |r| r.get(3),
            )
            .expect("explain host detail");
        assert!(
            plan_host.contains("idx_app_host_1h_lookup"),
            "expected idx_app_host_1h_lookup in query plan, got: {plan_host}"
        );

        let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
    }
}
