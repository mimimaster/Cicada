use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpui::Waker;
use tungstenite::Message;

use crate::contracts::{
    floor_hour, floor_minute, format_bytes_compact, local_day_int, now_unix_secs,
    ActiveConnection, LiveRates, FLUSH_INTERVAL_SECS, MAINTENANCE_INTERVAL_SECS,
    UNATTRIBUTED_APP_ID,
};
use crate::mihomo::api::{parse_raw_connections_snapshot, raw_conn_to_active, RawConnection};
use crate::mihomo::app_norm::{classify_route_borrowed, normalize_app_borrowed};
use crate::mihomo::transport::ControllerEndpoint;
use crate::storage::{FlushBatch, TrafficDb};

#[derive(Debug, Clone)]
pub enum CollectorCommand {
    SwitchEndpoint(ControllerEndpoint),
    SetSampleInterval(u64),
    /// Whether any Cicada window (main or popover) is visible.
    SetUiActive(bool),
    /// Whether the Connections tab is actively displayed and needs full `ActiveConnection` rows.
    SetLiveConnections(bool),
    SetShowTraySpeed(bool),
    ShrinkMemory,
    FlushNow,
    ClearHistory,
    Stop,
}

#[derive(Default)]
struct CollectorLockedState {
    active_connections: Arc<[ActiveConnection]>,
    last_error: Option<String>,
    /// Populated when a newly seen `.app` path needs icon extraction.
    pending_icon_apps: Vec<(i64, String)>,
}

/// Shared state between the collector thread and UI main thread.
/// Hot scalar metrics are lock-free atomics; `active_connections` is shared via O(1) `Arc`.
#[derive(Default)]
pub struct CollectorSharedState {
    live_up_bps: AtomicU64,
    live_down_bps: AtomicU64,
    active_conn_count: AtomicUsize,
    connected: AtomicBool,
    data_revision: AtomicU64,
    connections_revision: AtomicU64,
    locked: Mutex<CollectorLockedState>,
}

impl CollectorSharedState {
    #[inline]
    pub fn live_rates(&self) -> LiveRates {
        LiveRates {
            up_bps: self.live_up_bps.load(Ordering::Relaxed),
            down_bps: self.live_down_bps.load(Ordering::Relaxed),
        }
    }

    #[inline]
    pub fn active_conn_count(&self) -> usize {
        self.active_conn_count.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    #[inline]
    pub fn data_revision(&self) -> u64 {
        self.data_revision.load(Ordering::Acquire)
    }

    #[inline]
    pub fn connections_snapshot(&self) -> (Arc<[ActiveConnection]>, u64) {
        let rev = self.connections_revision.load(Ordering::Acquire);
        let conns = self
            .locked
            .lock()
            .map(|g| Arc::clone(&g.active_connections))
            .unwrap_or_else(|_| Arc::from([]));
        (conns, rev)
    }

    pub fn take_pending_icons(&self) -> Vec<(i64, String)> {
        self.locked
            .lock()
            .map(|mut g| std::mem::take(&mut g.pending_icon_apps))
            .unwrap_or_default()
    }

    fn set_rates(&self, rates: LiveRates) {
        self.live_up_bps.store(rates.up_bps, Ordering::Relaxed);
        self.live_down_bps.store(rates.down_bps, Ordering::Relaxed);
    }

    fn set_disconnected(&self, err: Option<String>) {
        self.connected.store(false, Ordering::Release);
        self.set_rates(LiveRates::default());
        self.active_conn_count.store(0, Ordering::Relaxed);
        if let Ok(mut g) = self.locked.lock() {
            if !g.active_connections.is_empty() {
                g.active_connections = Arc::from([]);
                self.connections_revision.fetch_add(1, Ordering::Release);
            }
            if err.is_some() {
                g.last_error = err;
            }
        }
    }

    fn clear_active_connections(&self) {
        if let Ok(mut g) = self.locked.lock() {
            if !g.active_connections.is_empty() {
                g.active_connections = Arc::from([]);
                self.connections_revision.fetch_add(1, Ordering::Release);
            }
        }
    }
}

pub struct CollectorHandle {
    tx: Sender<CollectorCommand>,
    shared: Arc<CollectorSharedState>,
    stop_flag: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl CollectorHandle {
    pub fn start(
        data_dir: PathBuf,
        initial_endpoint: Option<ControllerEndpoint>,
        sample_interval_ms: u64,
        show_tray_speed: bool,
        waker: Waker,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(CollectorSharedState::default());
        let stop_flag = Arc::new(AtomicBool::new(false));

        let shared_bg = Arc::clone(&shared);
        let stop_bg = Arc::clone(&stop_flag);
        let join = thread::Builder::new()
            .name("cicada-collector".to_string())
            .stack_size(512 * 1024)
            .spawn(move || {
                collector_loop(
                    data_dir,
                    initial_endpoint,
                    sample_interval_ms,
                    show_tray_speed,
                    rx,
                    shared_bg,
                    stop_bg,
                    waker,
                );
            })
            .map_err(|e| format!("启动采集线程失败: {e}"))?;

        Ok(Self {
            tx,
            shared,
            stop_flag,
            join: Some(join),
        })
    }

    pub fn shared(&self) -> Arc<CollectorSharedState> {
        Arc::clone(&self.shared)
    }

    pub fn send(&self, cmd: CollectorCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        let _ = self.tx.send(CollectorCommand::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for CollectorHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug, Clone, Copy)]
struct PrevConn {
    upload: u64,
    download: u64,
    generation: u64,
}

fn is_mihomo(process: &str, path: &str) -> bool {
    let exe = if path.trim().is_empty() {
        process
    } else {
        path
    };
    let name = exe.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    name.eq_ignore_ascii_case("mihomo") || name.eq_ignore_ascii_case("mihomo.exe")
}

/// Pure, unit-testable delta accounting engine for Mihomo `/connections` snapshots.
/// Guarantees `sum(app deltas) + unattributed_delta == global_delta` and handles
/// kernel restart counter resets without underflow or negative spikes.
#[derive(Default)]
pub struct DeltaTracker {
    initialized: bool,
    last_up_total: u64,
    last_down_total: u64,
    generation: u64,
    active_map: HashMap<String, PrevConn>,
    seen_icon_keys: HashSet<String>,
    rule_scratch: String,
}

impl DeltaTracker {
    pub fn reset_baseline(&mut self) {
        self.initialized = false;
        self.last_up_total = 0;
        self.last_down_total = 0;
        self.active_map.clear();
        if self.active_map.capacity() > 256 {
            self.active_map.shrink_to(64);
        }
    }

    pub fn should_request_icon(&mut self, app_key: &str) -> bool {
        if app_key.ends_with(".app") {
            if self.seen_icon_keys.contains(app_key) {
                false
            } else {
                self.seen_icon_keys.insert(app_key.to_string())
            }
        } else {
            false
        }
    }

    /// Zero-copy raw snapshot processing: avoids `serde_json::Value`, avoids duplicate
    /// `normalize_app`/`classify_route`, reuses `active_map` in place via generation stamp,
    /// and builds `Vec<ActiveConnection>` only when `build_conns` is true.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn process_raw_snapshot<F>(
        &mut self,
        now_ts: i64,
        up_total: u64,
        down_total: u64,
        conns: &[RawConnection<'_>],
        batch: &mut FlushBatch,
        build_conns: bool,
        mut resolve_app_id: F,
    ) -> (LiveRates, Option<Arc<[ActiveConnection]>>)
    where
        F: FnMut(&str, &str, &str, i64) -> i64,
    {
        self.generation = self.generation.wrapping_add(1);
        let cur_gen = self.generation;

        // Kernel restart or first sample after reconnect: establish clean baseline.
        if !self.initialized || up_total < self.last_up_total || down_total < self.last_down_total {
            self.initialized = true;
            self.last_up_total = up_total;
            self.last_down_total = down_total;
            self.active_map.clear();
            self.active_map.reserve(conns.len());

            let mut built = build_conns.then(|| Vec::with_capacity(conns.len()));
            for c in conns {
                if !c.id.is_empty() {
                    self.active_map.insert(
                        c.id.as_ref().to_string(),
                        PrevConn {
                            upload: c.upload,
                            download: c.download,
                            generation: cur_gen,
                        },
                    );
                }
                if let Some(ref mut list) = built {
                    let route = classify_route_borrowed(&c.chains);
                    let norm =
                        normalize_app_borrowed(&c.metadata.process, &c.metadata.process_path);
                    list.push(raw_conn_to_active(
                        c,
                        norm.display_name,
                        route.route_type == 1,
                    ));
                }
            }
            return (LiveRates::default(), built.map(Arc::from));
        }

        let mut global_delta_up = up_total.saturating_sub(self.last_up_total);
        let mut global_delta_down = down_total.saturating_sub(self.last_down_total);
        self.last_up_total = up_total;
        self.last_down_total = down_total;

        let minute_ts = floor_minute(now_ts);
        let hour_ts = floor_hour(now_ts);
        let day = local_day_int(now_ts);

        let mut sum_conn_up = 0_u64;
        let mut sum_conn_down = 0_u64;
        let mut built = build_conns.then(|| Vec::with_capacity(conns.len()));

        for c in conns {
            let (delta_up, delta_down, is_new) = if !c.id.is_empty() {
                if let Some(prev) = self.active_map.get_mut(c.id.as_ref()) {
                    let du = c.upload.saturating_sub(prev.upload);
                    let dd = c.download.saturating_sub(prev.download);
                    prev.upload = c.upload;
                    prev.download = c.download;
                    prev.generation = cur_gen;
                    (du, dd, false)
                } else {
                    self.active_map.insert(
                        c.id.as_ref().to_string(),
                        PrevConn {
                            upload: c.upload,
                            download: c.download,
                            generation: cur_gen,
                        },
                    );
                    (c.upload, c.download, true)
                }
            } else {
                (c.upload, c.download, true)
            };

            let has_delta = delta_up != 0 || delta_down != 0 || is_new;
            if !has_delta && built.is_none() {
                continue;
            }

            let norm = normalize_app_borrowed(&c.metadata.process, &c.metadata.process_path);
            let route = classify_route_borrowed(&c.chains);

            if let Some(ref mut list) = built {
                list.push(raw_conn_to_active(
                    c,
                    norm.display_name,
                    route.route_type == 1,
                ));
            }

            if !has_delta {
                continue;
            }

            // Retain the per-connection baseline and live diagnostics. Remove the
            // transport delta before calculating the unattributed remainder.
            if is_mihomo(&c.metadata.process, &c.metadata.process_path) {
                global_delta_up = global_delta_up.saturating_sub(delta_up);
                global_delta_down = global_delta_down.saturating_sub(delta_down);
                continue;
            }

            sum_conn_up = sum_conn_up.saturating_add(delta_up);
            sum_conn_down = sum_conn_down.saturating_add(delta_down);

            let app_id = resolve_app_id(norm.app_key, norm.display_name, norm.category, now_ts);

            batch.add_app_delta(
                minute_ts,
                day,
                app_id,
                route.route_type,
                route.proxy_node,
                route.proxy_group,
                delta_up,
                delta_down,
                is_new,
            );

            let target_host = if !c.metadata.host.is_empty() {
                c.metadata.host.as_ref()
            } else {
                c.metadata.destination_ip.as_ref()
            };
            if !target_host.is_empty() && app_id != UNATTRIBUTED_APP_ID {
                let rule_str: &str = if c.rule_payload.is_empty() {
                    c.rule.as_ref()
                } else {
                    self.rule_scratch.clear();
                    self.rule_scratch.push_str(&c.rule);
                    self.rule_scratch.push(':');
                    self.rule_scratch.push_str(&c.rule_payload);
                    self.rule_scratch.as_str()
                };
                batch.add_host_delta(
                    hour_ts,
                    app_id,
                    target_host,
                    route.route_type,
                    route.proxy_node,
                    rule_str,
                    norm.sub_process,
                    delta_up,
                    delta_down,
                    is_new,
                );
            }
        }

        self.active_map.retain(|_, v| v.generation == cur_gen);
        if self.active_map.capacity() > 256 && self.active_map.len() * 4 < self.active_map.capacity()
        {
            self.active_map.shrink_to(self.active_map.len().max(64));
        }

        // Attribute short-lived / disappeared connections delta to app_id = 0.
        let unattr_up = global_delta_up.saturating_sub(sum_conn_up);
        let unattr_down = global_delta_down.saturating_sub(sum_conn_down);
        if unattr_up > 0 || unattr_down > 0 {
            batch.add_app_delta(
                minute_ts,
                day,
                UNATTRIBUTED_APP_ID,
                1,
                "",
                "",
                unattr_up,
                unattr_down,
                false,
            );
        }

        (
            LiveRates {
                up_bps: global_delta_up,
                down_bps: global_delta_down,
            },
            built.map(Arc::from),
        )
    }

    pub fn process_snapshot<F>(
        &mut self,
        now_ts: i64,
        up_total: u64,
        down_total: u64,
        conns: &[ActiveConnection],
        batch: &mut FlushBatch,
        mut resolve_app_id: F,
    ) -> LiveRates
    where
        F: FnMut(&str, &str, &str, i64) -> i64,
    {
        self.generation = self.generation.wrapping_add(1);
        let cur_gen = self.generation;

        if !self.initialized || up_total < self.last_up_total || down_total < self.last_down_total {
            self.initialized = true;
            self.last_up_total = up_total;
            self.last_down_total = down_total;
            self.active_map.clear();
            for c in conns {
                if !c.id.is_empty() {
                    self.active_map.insert(
                        c.id.clone(),
                        PrevConn {
                            upload: c.upload,
                            download: c.download,
                            generation: cur_gen,
                        },
                    );
                }
            }
            return LiveRates::default();
        }

        let mut global_delta_up = up_total.saturating_sub(self.last_up_total);
        let mut global_delta_down = down_total.saturating_sub(self.last_down_total);
        self.last_up_total = up_total;
        self.last_down_total = down_total;

        let minute_ts = floor_minute(now_ts);
        let hour_ts = floor_hour(now_ts);
        let day = local_day_int(now_ts);

        let mut sum_conn_up = 0_u64;
        let mut sum_conn_down = 0_u64;

        for c in conns {
            let (delta_up, delta_down, is_new) = if !c.id.is_empty() {
                if let Some(prev) = self.active_map.get_mut(&c.id) {
                    let du = c.upload.saturating_sub(prev.upload);
                    let dd = c.download.saturating_sub(prev.download);
                    prev.upload = c.upload;
                    prev.download = c.download;
                    prev.generation = cur_gen;
                    (du, dd, false)
                } else {
                    self.active_map.insert(
                        c.id.clone(),
                        PrevConn {
                            upload: c.upload,
                            download: c.download,
                            generation: cur_gen,
                        },
                    );
                    (c.upload, c.download, true)
                }
            } else {
                (c.upload, c.download, true)
            };

            if delta_up == 0 && delta_down == 0 && !is_new {
                continue;
            }

            // Retain the per-connection baseline and live diagnostics. Remove the
            // transport delta before calculating the unattributed remainder.
            if is_mihomo(&c.process, &c.process_path) {
                global_delta_up = global_delta_up.saturating_sub(delta_up);
                global_delta_down = global_delta_down.saturating_sub(delta_down);
                continue;
            }

            sum_conn_up = sum_conn_up.saturating_add(delta_up);
            sum_conn_down = sum_conn_down.saturating_add(delta_down);

            let norm = normalize_app_borrowed(&c.process, &c.process_path);
            let app_id = resolve_app_id(norm.app_key, norm.display_name, norm.category, now_ts);
            let route = classify_route_borrowed(&c.chains);

            batch.add_app_delta(
                minute_ts,
                day,
                app_id,
                route.route_type,
                route.proxy_node,
                route.proxy_group,
                delta_up,
                delta_down,
                is_new,
            );

            let target_host = if !c.host.is_empty() {
                c.host.as_str()
            } else {
                c.destination_ip.as_str()
            };
            if !target_host.is_empty() && app_id != UNATTRIBUTED_APP_ID {
                batch.add_host_delta(
                    hour_ts,
                    app_id,
                    target_host,
                    route.route_type,
                    route.proxy_node,
                    &c.rule,
                    norm.sub_process,
                    delta_up,
                    delta_down,
                    is_new,
                );
            }
        }

        self.active_map.retain(|_, v| v.generation == cur_gen);

        let unattr_up = global_delta_up.saturating_sub(sum_conn_up);
        let unattr_down = global_delta_down.saturating_sub(sum_conn_down);
        if unattr_up > 0 || unattr_down > 0 {
            batch.add_app_delta(
                minute_ts,
                day,
                UNATTRIBUTED_APP_ID,
                1,
                "",
                "",
                unattr_up,
                unattr_down,
                false,
            );
        }

        LiveRates {
            up_bps: global_delta_up,
            down_bps: global_delta_down,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collector_loop(
    data_dir: PathBuf,
    mut endpoint: Option<ControllerEndpoint>,
    mut sample_interval_ms: u64,
    mut show_tray_speed: bool,
    rx: Receiver<CollectorCommand>,
    shared: Arc<CollectorSharedState>,
    stop_flag: Arc<AtomicBool>,
    waker: Waker,
) {
    let mut db = match TrafficDb::open(&data_dir) {
        Ok(db) => db,
        Err(err) => {
            shared.set_disconnected(Some(err));
            waker.wake();
            return;
        }
    };

    let _ = db.run_maintenance(now_unix_secs());

    let mut tracker = DeltaTracker::default();
    let mut batch = FlushBatch::default();
    let mut last_flush = Instant::now();
    let mut last_maint = Instant::now();
    let mut ui_active = false;
    let mut live_conns_active = false;
    let mut shared_has_conns = false;
    let mut backoff_ms = 500_u64;
    let mut last_tray_speed_label = String::new();
    let mut last_tray_wake = Instant::now() - Duration::from_secs(10);
    let mut seen_icon_app_ids: HashSet<i64> = HashSet::new();

    while !stop_flag.load(Ordering::Acquire) {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                CollectorCommand::SwitchEndpoint(ep) => {
                    endpoint = Some(ep);
                    tracker.reset_baseline();
                    backoff_ms = 500;
                }
                CollectorCommand::SetSampleInterval(ms) => {
                    sample_interval_ms = ms.clamp(250, 5000);
                }
                CollectorCommand::SetUiActive(active) => {
                    ui_active = active;
                    if !active {
                        live_conns_active = false;
                        if shared_has_conns {
                            shared.clear_active_connections();
                            shared_has_conns = false;
                        }
                    }
                }
                CollectorCommand::SetLiveConnections(active) => {
                    live_conns_active = active;
                    if !active && shared_has_conns {
                        shared.clear_active_connections();
                        shared_has_conns = false;
                    }
                }
                CollectorCommand::SetShowTraySpeed(show) => {
                    show_tray_speed = show;
                    last_tray_speed_label.clear();
                }
                CollectorCommand::ShrinkMemory => {
                    db.shrink_memory();
                }
                CollectorCommand::FlushNow => {
                    let _ = db.flush_batch(&batch);
                    batch.clear();
                    last_flush = Instant::now();
                    shared.data_revision.fetch_add(1, Ordering::Release);
                    waker.wake();
                }
                CollectorCommand::ClearHistory => {
                    batch.clear();
                    seen_icon_app_ids.clear();
                    let _ = db.clear_traffic_history();
                    shared.data_revision.fetch_add(1, Ordering::Release);
                    waker.wake();
                }
                CollectorCommand::Stop => {
                    let _ = db.flush_batch(&batch);
                    return;
                }
            }
        }

        let Some(ref ep) = endpoint else {
            shared.set_disconnected(None);
        shared_has_conns = false;
            thread::sleep(Duration::from_millis(250));
            continue;
        };

        let path = format!("/connections?interval={sample_interval_ms}");
        let mut ws = match ep.connect_ws(&path, Duration::from_millis(sample_interval_ms + 2500)) {
            Ok(ws) => {
                backoff_ms = 500;
                tracker.reset_baseline();
                shared.connected.store(true, Ordering::Release);
                if let Ok(mut g) = shared.locked.lock() {
                    g.last_error = None;
                }
                last_tray_speed_label.clear();
                waker.wake();
                ws
            }
            Err(err) => {
                shared.set_disconnected(Some(err));
                waker.wake();
                thread::sleep(Duration::from_millis(backoff_ms));
                backoff_ms = (backoff_ms * 2).min(8000);
                continue;
            }
        };

        let mut last_sample_instant = Instant::now();
        loop {
            if stop_flag.load(Ordering::Acquire) {
                let _ = db.flush_batch(&batch);
                return;
            }

            let mut need_reconnect = false;
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    CollectorCommand::SwitchEndpoint(new_ep) => {
                        let _ = db.flush_batch(&batch);
                        batch.clear();
                        endpoint = Some(new_ep);
                        tracker.reset_baseline();
                        backoff_ms = 500;
                        need_reconnect = true;
                    }
                    CollectorCommand::SetSampleInterval(ms) => {
                        sample_interval_ms = ms.clamp(250, 5000);
                        need_reconnect = true;
                    }
                    CollectorCommand::SetUiActive(active) => {
                        ui_active = active;
                        if !active {
                            live_conns_active = false;
                            if shared_has_conns {
                                shared.clear_active_connections();
                                shared_has_conns = false;
                            }
                        }
                    }
                    CollectorCommand::SetLiveConnections(active) => {
                        live_conns_active = active;
                        if !active && shared_has_conns {
                            shared.clear_active_connections();
                            shared_has_conns = false;
                        }
                    }
                    CollectorCommand::SetShowTraySpeed(show) => {
                        show_tray_speed = show;
                        last_tray_speed_label.clear();
                    }
                    CollectorCommand::ShrinkMemory => {
                        db.shrink_memory();
                    }
                    CollectorCommand::FlushNow => {
                        let _ = db.flush_batch(&batch);
                        batch.clear();
                        last_flush = Instant::now();
                        shared.data_revision.fetch_add(1, Ordering::Release);
                        waker.wake();
                    }
                    CollectorCommand::ClearHistory => {
                        batch.clear();
                        seen_icon_app_ids.clear();
                        let _ = db.clear_traffic_history();
                        shared.data_revision.fetch_add(1, Ordering::Release);
                        waker.wake();
                    }
                    CollectorCommand::Stop => {
                        let _ = db.flush_batch(&batch);
                        return;
                    }
                }
            }
            if need_reconnect {
                let _ = ws.close(None);
                break;
            }

            match ws.read() {
                Ok(Message::Text(txt)) => {
                    let now_ts = now_unix_secs();
                    let elapsed_s = last_sample_instant.elapsed().as_secs_f64().max(0.2);
                    last_sample_instant = Instant::now();

                    if let Some(raw) = parse_raw_connections_snapshot(&txt) {
                        let raw_conns = raw.connections.as_deref().unwrap_or(&[]);
                        let conn_count = raw_conns.len();
                        let mut new_icons: Vec<(i64, String)> = Vec::new();

                        let (raw_delta, built_conns) = tracker.process_raw_snapshot(
                            now_ts,
                            raw.upload_total,
                            raw.download_total,
                            raw_conns,
                            &mut batch,
                            live_conns_active,
                            |app_key, display_name, category, ts| {
                                let id = db
                                    .ensure_app(app_key, display_name, category, None, ts)
                                    .unwrap_or(UNATTRIBUTED_APP_ID);
                                if id != UNATTRIBUTED_APP_ID
                                    && app_key.ends_with(".app")
                                    && seen_icon_app_ids.insert(id)
                                {
                                    new_icons.push((id, app_key.to_string()));
                                }
                                id
                            },
                        );

                        let rates = LiveRates {
                            up_bps: (raw_delta.up_bps as f64 / elapsed_s) as u64,
                            down_bps: (raw_delta.down_bps as f64 / elapsed_s) as u64,
                        };

                        let flushed = if last_flush.elapsed()
                            >= Duration::from_secs(FLUSH_INTERVAL_SECS)
                            && !batch.is_empty()
                        {
                            let ok = db.flush_batch(&batch).is_ok();
                            if ok {
                                batch.clear();
                                last_flush = Instant::now();
                            }
                            ok
                        } else {
                            false
                        };

                        if last_maint.elapsed() >= Duration::from_secs(MAINTENANCE_INTERVAL_SECS) {
                            let _ = db.run_maintenance(now_ts);
                            last_maint = Instant::now();
                        }

                        shared.set_rates(rates);
                        shared.active_conn_count.store(conn_count, Ordering::Relaxed);
                        if flushed {
                            shared.data_revision.fetch_add(1, Ordering::Release);
                        }

                        let need_lock = built_conns.is_some()
                            || !new_icons.is_empty()
                            || (!live_conns_active && shared_has_conns);
                        if need_lock {
                            if let Ok(mut g) = shared.locked.lock() {
                                if let Some(conns_arc) = built_conns {
                                    shared_has_conns = !conns_arc.is_empty();
                                    g.active_connections = conns_arc;
                                    shared.connections_revision.fetch_add(1, Ordering::Release);
                                } else if !live_conns_active && shared_has_conns {
                                    g.active_connections = Arc::from([]);
                                    shared_has_conns = false;
                                    shared.connections_revision.fetch_add(1, Ordering::Release);
                                }
                                if !new_icons.is_empty() {
                                    g.pending_icon_apps.extend(new_icons);
                                }
                            }
                        }

                        // Avoid waking the UI event loop while hidden unless tray text actually changed.
                        let wake_for_tray = if show_tray_speed
                            && last_tray_wake.elapsed() >= Duration::from_millis(900)
                        {
                            let next_label = format!(
                                "{}|{}",
                                format_bytes_compact(rates.up_bps),
                                format_bytes_compact(rates.down_bps)
                            );
                            if next_label != last_tray_speed_label {
                                last_tray_speed_label = next_label;
                                last_tray_wake = Instant::now();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };

                        if ui_active || flushed || wake_for_tray {
                            waker.wake();
                        }
                    }
                }
                Ok(Message::Ping(payload)) => {
                    let _ = ws.send(Message::Pong(payload));
                }
                Ok(Message::Close(_)) => {
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    break;
                }
            }
        }

        shared.set_disconnected(None);
        shared_has_conns = false;
        let _ = db.flush_batch(&batch);
        batch.clear();
        waker.wake();
        thread::sleep(Duration::from_millis(backoff_ms));
        backoff_ms = (backoff_ms * 2).min(8000);
    }
    let _ = db.flush_batch(&batch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_tracker_aligns_total_and_handles_restart_reset() {
        let mut tracker = DeltaTracker::default();
        let mut batch = FlushBatch::default();
        let mut next_id = 1_i64;
        let mut app_map: HashMap<String, i64> = HashMap::new();
        let mut resolve = |key: &str, _name: &str, _cat: &str, _ts: i64| -> i64 {
            *app_map.entry(key.to_string()).or_insert_with(|| {
                let id = next_id;
                next_id += 1;
                id
            })
        };

        let c1 = ActiveConnection {
            id: "conn-1".to_string(),
            host: "example.com".to_string(),
            process: "Google Chrome Helper".to_string(),
            process_path: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome Helper"
                .to_string(),
            chains: vec!["HK-01".to_string(), "Proxy".to_string()],
            upload: 100,
            download: 500,
            ..Default::default()
        };

        // First snapshot sets baseline only.
        tracker.process_snapshot(
            1_767_100_000,
            100,
            500,
            std::slice::from_ref(&c1),
            &mut batch,
            &mut resolve,
        );
        assert!(batch.is_empty());

        // Second snapshot: conn-1 adds +50 up / +200 down; global adds +80 up / +350 down
        // -> short connection fallback must get +30 up / +150 down.
        let mut c1_next = c1.clone();
        c1_next.upload = 150;
        c1_next.download = 700;
        let rates = tracker.process_snapshot(
            1_767_100_001,
            180,
            850,
            &[c1_next],
            &mut batch,
            &mut resolve,
        );
        assert_eq!(rates.up_bps, 80);
        assert_eq!(rates.down_bps, 350);

        let sum_up: u64 = batch.apps.values().map(|d| d.up_bytes).sum();
        let sum_down: u64 = batch.apps.values().map(|d| d.down_bytes).sum();
        assert_eq!(sum_up, 80);
        assert_eq!(sum_down, 350);

        let unattr_up: u64 = batch
            .apps
            .iter()
            .filter(|(k, _)| k.app_id == UNATTRIBUTED_APP_ID)
            .map(|(_, v)| v.up_bytes)
            .sum();
        assert_eq!(unattr_up, 30);

        // Simulated kernel restart: totals drop back to 0 -> must reset cleanly without panic/underflow.
        batch.clear();
        tracker.process_snapshot(1_767_100_002, 10, 20, &[], &mut batch, &mut resolve);
        assert!(batch.is_empty());
    }

    #[test]
    fn kernel_transport_is_excluded_but_client_traffic_and_short_connections_remain() {
        let json = r#"{
            "uploadTotal": 180, "downloadTotal": 850,
            "connections": [
                {"id":"kernel", "upload":100, "download":500, "metadata":{
                    "processPath":"/Applications/Cicada.app/Contents/Resources/bin/mihomo", "host":"node.example.com"}},
                {"id":"client", "upload":50, "download":300, "metadata":{
                    "process":"cicada", "processPath":"/Applications/Cicada.app/Contents/MacOS/cicada", "host":"example.com"}}
            ]
        }"#;
        let snap = parse_raw_connections_snapshot(json).unwrap();
        let mut tracker = DeltaTracker::default();
        let mut batch = FlushBatch::default();
        let resolve = |_: &str, name: &str, _: &str, _: i64| {
            assert_eq!(name, "Cicada");
            1
        };
        tracker.process_raw_snapshot(0, 0, 0, &[], &mut batch, false, resolve);
        let (rates, live) = tracker.process_raw_snapshot(
            1,
            snap.upload_total,
            snap.download_total,
            snap.connections.as_deref().unwrap(),
            &mut batch,
            true,
            resolve,
        );
        assert_eq!((rates.up_bps, rates.down_bps), (80, 350));
        assert_eq!(batch.hosts.len(), 1);
        assert_eq!(batch.hosts.values().next().unwrap().up_bytes, 50);
        let (_, short) = batch
            .apps
            .iter()
            .find(|(k, _)| k.app_id == UNATTRIBUTED_APP_ID)
            .unwrap();
        assert_eq!((short.up_bytes, short.down_bytes), (30, 50));
        let mut live = live.unwrap().to_vec();
        assert_eq!(live.len(), 2);
        live[0].upload += 50;
        live[0].download += 100;
        batch.clear();
        let rates = tracker.process_snapshot(2, 230, 950, &live, &mut batch, resolve);
        assert_eq!((rates.up_bps, rates.down_bps), (0, 0));
        assert!(batch.is_empty());
        assert!(is_mihomo("MIHOMO.EXE", ""));
        assert!(!is_mihomo("mihomo-helper", ""));
    }

    #[test]
    fn raw_snapshot_skips_active_conns_when_inactive_and_builds_when_active() {
        let raw_json_1 = r#"{
            "uploadTotal": 100,
            "downloadTotal": 500,
            "connections": [{
                "id": "c-1",
                "upload": 100,
                "download": 500,
                "rule": "DOMAIN-SUFFIX",
                "rulePayload": "example.com",
                "chains": ["HK-01", "Proxy"],
                "metadata": {
                    "host": "example.com",
                    "destinationIP": "1.1.1.1",
                    "destinationPort": "443",
                    "network": "tcp",
                    "process": "Google Chrome Helper",
                    "processPath": "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome Helper"
                }
            }]
        }"#;
        let raw_json_2 = r#"{
            "uploadTotal": 250,
            "downloadTotal": 1100,
            "connections": [{
                "id": "c-1",
                "upload": 200,
                "download": 900,
                "rule": "DOMAIN-SUFFIX",
                "rulePayload": "example.com",
                "chains": ["HK-01", "Proxy"],
                "metadata": {
                    "host": "example.com",
                    "destinationIP": "1.1.1.1",
                    "destinationPort": "443",
                    "network": "tcp",
                    "process": "Google Chrome Helper",
                    "processPath": "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome Helper"
                }
            }]
        }"#;

        let mut tracker = DeltaTracker::default();
        let mut batch = FlushBatch::default();
        let mut resolve = |_k: &str, _n: &str, _c: &str, _ts: i64| 1_i64;

        let snap1 = parse_raw_connections_snapshot(raw_json_1).expect("parse 1");
        let (_, built1) = tracker.process_raw_snapshot(
            1_767_100_000,
            snap1.upload_total,
            snap1.download_total,
            snap1.connections.as_deref().unwrap_or(&[]),
            &mut batch,
            false,
            &mut resolve,
        );
        assert!(built1.is_none());

        let snap2 = parse_raw_connections_snapshot(raw_json_2).expect("parse 2");
        let (rates, built2) = tracker.process_raw_snapshot(
            1_767_100_001,
            snap2.upload_total,
            snap2.download_total,
            snap2.connections.as_deref().unwrap_or(&[]),
            &mut batch,
            true,
            &mut resolve,
        );
        assert_eq!(rates.up_bps, 150);
        assert_eq!(rates.down_bps, 600);
        let list = built2.expect("built active connections");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].app_display_name, "Google Chrome");
        assert_eq!(list[0].rule, "DOMAIN-SUFFIX:example.com");
        assert!(list[0].is_proxy);
    }
}
