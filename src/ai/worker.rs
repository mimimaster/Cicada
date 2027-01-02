use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpui::Waker;

use crate::ai::custom_domain::{domain_source_id, sync_newapi_domain, test_newapi_connection, DomainTestResult};
use crate::ai::engine_bridge::{run_tm_core_subprocess, scan_piwin_usage_db};
use crate::ai::pricing::PricingEngine;
use crate::ai::reconcile::{compute_reconcile_report, ReconcileParams};
use crate::contracts::{
    day_int_days_ago, now_unix_secs, AiDomainTrafficSummary, AiEventRecord, AiLedgerSnapshot,
    AiPricingMetaRow, AiReconcileReport, AiSettings, AiSourceStatusRow, AiTimeRange,
    CustomAiDomainConfig, CustomDomainAdapter, PricingUpdateMode, AI_EVENT_RETENTION_DAYS,
    AI_SOURCE_CUSTOM_DOMAIN_API, AI_SOURCE_LOCAL_TOOL, AI_TIER_REPORTED,
};
use crate::storage::{AiDb, AiSecrets, TrafficDb};

const AI_WORKER_STACK_BYTES: usize = 2 * 1024 * 1024;
const REPRICE_BATCH_SIZE: usize = 1000;

#[derive(Debug, Clone)]
pub enum AiCommand {
    ScanNow {
        force_unpause: bool,
    },
    RefreshPricing {
        force: bool,
    },
    SyncDomain {
        domain_id: String,
    },
    TestCustomDomain {
        cfg: CustomAiDomainConfig,
        token_override: Option<String>,
    },
    UpdateConfig {
        settings: AiSettings,
        proxy_url: Option<String>,
    },
    SetRange(AiTimeRange),
    SetSelectedDay(Option<i32>),
    SetUiVisible(bool),
    RecordReconcileDecision {
        local: Box<AiEventRecord>,
        domain: Box<AiEventRecord>,
        verdict: String,
    },
    ClearDomainData(String),
    ClearAllAiData,
    RefreshSnapshot,
    Stop,
}

#[derive(Debug, Default)]
struct AiLockedView {
    local_ledger: AiLedgerSnapshot,
    domain_ledger: AiLedgerSnapshot,
    domain_traffic: Vec<AiDomainTrafficSummary>,
    source_states: Vec<AiSourceStatusRow>,
    pricing_meta: Vec<AiPricingMetaRow>,
    reconcile: Option<AiReconcileReport>,
    last_error: Option<String>,
    last_domain_test: Option<(String, DomainTestResult)>,
    last_pricing_version: String,
}

#[derive(Default)]
pub struct AiSharedState {
    revision: AtomicU64,
    scanning: AtomicBool,
    locked: Mutex<AiLockedView>,
}

impl AiSharedState {
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> (
        AiLedgerSnapshot,
        AiLedgerSnapshot,
        Vec<AiDomainTrafficSummary>,
        Vec<AiSourceStatusRow>,
        Vec<AiPricingMetaRow>,
        Option<AiReconcileReport>,
        Option<String>,
    ) {
        let g = self.locked.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.local_ledger.clone(),
            g.domain_ledger.clone(),
            g.domain_traffic.clone(),
            g.source_states.clone(),
            g.pricing_meta.clone(),
            g.reconcile.clone(),
            g.last_error.clone(),
        )
    }

    pub fn take_last_domain_test(&self) -> Option<(String, DomainTestResult)> {
        self.locked
            .lock()
            .ok()
            .and_then(|mut g| g.last_domain_test.take())
    }
}

pub struct AiWorkerHandle {
    tx: Sender<AiCommand>,
    shared: Arc<AiSharedState>,
    stop_flag: Arc<AtomicBool>,
    cancel_scan: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AiWorkerHandle {
    pub fn start(
        data_dir: PathBuf,
        initial_settings: AiSettings,
        initial_proxy_url: Option<String>,
        waker: Waker,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(AiSharedState::default());
        let stop_flag = Arc::new(AtomicBool::new(false));
        let cancel_scan = Arc::new(AtomicBool::new(false));

        let shared_bg = Arc::clone(&shared);
        let stop_bg = Arc::clone(&stop_flag);
        let cancel_bg = Arc::clone(&cancel_scan);
        let join = thread::Builder::new()
            .name("cicada-ai-worker".to_string())
            .stack_size(AI_WORKER_STACK_BYTES)
            .spawn(move || {
                ai_worker_loop(
                    data_dir,
                    initial_settings,
                    initial_proxy_url,
                    rx,
                    shared_bg,
                    stop_bg,
                    cancel_bg,
                    waker,
                );
            })
            .map_err(|e| format!("启动 AI 统计线程失败: {e}"))?;

        Ok(Self {
            tx,
            shared,
            stop_flag,
            cancel_scan,
            join: Some(join),
        })
    }

    pub fn shared(&self) -> Arc<AiSharedState> {
        Arc::clone(&self.shared)
    }

    pub fn send(&self, cmd: AiCommand) {
        if matches!(cmd, AiCommand::ClearAllAiData | AiCommand::Stop) {
            self.cancel_scan.store(true, Ordering::Release);
        }
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&mut self) {
        self.cancel_scan.store(true, Ordering::Release);
        self.stop_flag.store(true, Ordering::Release);
        let _ = self.tx.send(AiCommand::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for AiWorkerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn ai_worker_loop(
    data_dir: PathBuf,
    mut settings: AiSettings,
    mut proxy_url: Option<String>,
    rx: Receiver<AiCommand>,
    shared: Arc<AiSharedState>,
    stop_flag: Arc<AtomicBool>,
    cancel_scan: Arc<AtomicBool>,
    waker: Waker,
) {
    let mut db = match AiDb::open(&data_dir) {
        Ok(db) => db,
        Err(err) => {
            if let Ok(mut g) = shared.locked.lock() {
                g.last_error = Some(err);
            }
            shared.revision.fetch_add(1, Ordering::Release);
            waker.wake();
            return;
        }
    };

    let pricing = PricingEngine::new(&data_dir);
    let _ = db.run_maintenance(now_unix_secs());
    for meta in &pricing.snapshot().meta {
        let _ = db.upsert_pricing_meta(meta);
    }

    let mut range = AiTimeRange::Today;
    let mut selected_day: Option<i32> = None;
    let mut ui_visible = true;
    let mut last_scan = Instant::now() - Duration::from_secs(3600);
    let mut last_pricing_check: Option<Instant> = None;

    // Reprice any rows stamped with an older pricing matcher version immediately on startup.
    reprice_all_stale(&mut db, &pricing, &settings, &stop_flag);
    refresh_shared_view(
        &data_dir,
        &db,
        &settings,
        &pricing,
        range,
        selected_day,
        &shared,
        &waker,
    );

    while !stop_flag.load(Ordering::Acquire) {
        let mut trigger_scan = false;
        let mut trigger_pricing = false;
        let mut force_pricing = false;
        let mut refresh_view = false;

        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(cmd) => {
                let mut batch = vec![cmd];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                for c in batch {
                    match c {
                        AiCommand::Stop => return,
                        AiCommand::ScanNow { force_unpause } => {
                            if force_unpause {
                                settings.paused_after_clear = false;
                            }
                            cancel_scan.store(false, Ordering::Release);
                            trigger_scan = true;
                        }
                        AiCommand::RefreshPricing { force } => {
                            trigger_pricing = true;
                            force_pricing |= force;
                        }
                        AiCommand::SyncDomain { domain_id } => {
                            if let Some(cfg) = settings.custom_domains.iter().find(|d| d.id == domain_id) {
                                sync_single_domain(&data_dir, &mut db, cfg, &settings, proxy_url.as_deref(), &shared, &waker);
                                refresh_view = true;
                            }
                        }
                        AiCommand::TestCustomDomain { cfg, token_override } => {
                            let secrets = AiSecrets::load(&data_dir);
                            let token = token_override
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .or_else(|| secrets.get(&cfg.id))
                                .unwrap_or("");
                            let effective_proxy = if settings.use_cicada_proxy_for_ai
                                && settings.pricing_mode != PricingUpdateMode::OfflineTableOnly
                            {
                                proxy_url.as_deref()
                            } else {
                                None
                            };
                            let res = test_newapi_connection(&cfg, token, effective_proxy);
                            if let Ok(mut g) = shared.locked.lock() {
                                g.last_domain_test = Some((cfg.id.clone(), res));
                            }
                            shared.revision.fetch_add(1, Ordering::Release);
                            waker.wake();
                        }
                        AiCommand::UpdateConfig {
                            settings: next_settings,
                            proxy_url: next_proxy,
                        } => {
                            settings = next_settings;
                            proxy_url = next_proxy;
                            refresh_view = true;
                        }
                        AiCommand::SetRange(r) => {
                            if range != r || selected_day.is_some() {
                                range = r;
                                selected_day = None;
                                refresh_view = true;
                            }
                        }
                        AiCommand::SetSelectedDay(day) => {
                            if selected_day != day {
                                selected_day = day;
                                refresh_view = true;
                            }
                        }
                        AiCommand::SetUiVisible(vis) => {
                            ui_visible = vis;
                        }
                        AiCommand::RecordReconcileDecision {
                            local,
                            domain,
                            verdict,
                        } => {
                            if let Err(e) = db.record_reconcile_decision(&local, &domain, &verdict, now_unix_secs()) {
                                if let Ok(mut g) = shared.locked.lock() {
                                    g.last_error = Some(e);
                                }
                            }
                            refresh_view = true;
                        }
                        AiCommand::ClearDomainData(id) => {
                            let sid = domain_source_id(&id);
                            let _ = db.clear_domain_data(&sid);
                            refresh_view = true;
                        }
                        AiCommand::ClearAllAiData => {
                            cancel_scan.store(false, Ordering::Release);
                            let _ = db.clear_all_ai_data();
                            // Clear tm-core cached usage artifacts without touching user secrets/traffic/source logs.
                            let _ = std::fs::remove_dir_all(data_dir.join("ai_engine").join("cache"));
                            settings.paused_after_clear = true;
                            refresh_view = true;
                        }
                        AiCommand::RefreshSnapshot => {
                            refresh_view = true;
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        // Scheduled pricing refresh (runs immediately on launch when None, then every TTL).
        if settings.enabled
            && settings.pricing_mode == PricingUpdateMode::AutoRealtime
            && last_pricing_check
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(settings.pricing_ttl_secs.max(60)))
        {
            trigger_pricing = true;
        }

        if trigger_pricing {
            last_pricing_check = Some(Instant::now());
            let effective_proxy = if settings.use_cicada_proxy_for_ai {
                proxy_url.as_deref()
            } else {
                None
            };
            if let Ok((changed, meta)) = pricing.refresh(
                settings.pricing_mode,
                settings.pricing_ttl_secs,
                force_pricing,
                settings.custom_pricing_url.as_deref(),
                effective_proxy,
            ) {
                for m in &meta {
                    let _ = db.upsert_pricing_meta(m);
                }
                if changed || force_pricing {
                    reprice_all_stale(&mut db, &pricing, &settings, &stop_flag);
                }
                refresh_view = true;
            }
        }

        // Scheduled scan interval adapts to window visibility.
        let interval_secs = if ui_visible {
            settings.scan_interval_secs
        } else {
            settings.hidden_scan_interval_secs
        };
        if !trigger_scan
            && settings.enabled
            && !settings.paused_after_clear
            && interval_secs > 0
            && last_scan.elapsed() >= Duration::from_secs(interval_secs)
        {
            trigger_scan = true;
        }

        if trigger_scan && settings.enabled && !settings.paused_after_clear {
            last_scan = Instant::now();
            shared.scanning.store(true, Ordering::Release);
            shared.revision.fetch_add(1, Ordering::Release);
            waker.wake();

            let scan_res = run_full_scan(
                &data_dir,
                &mut db,
                &pricing,
                &settings,
                proxy_url.as_deref(),
                &cancel_scan,
            );
            shared.scanning.store(false, Ordering::Release);
            if let Ok(mut g) = shared.locked.lock() {
                g.last_error = scan_res.err();
            }
            let _ = db.run_maintenance(now_unix_secs());
            db.shrink_memory();
            refresh_view = true;
        }

        if refresh_view {
            refresh_shared_view(
                &data_dir,
                &db,
                &settings,
                &pricing,
                range,
                selected_day,
                &shared,
                &waker,
            );
        }
    }
}

fn run_full_scan(
    data_dir: &PathBuf,
    db: &mut AiDb,
    pricing: &PricingEngine,
    settings: &AiSettings,
    proxy_url: Option<&str>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let now = now_unix_secs();
    let cutoff_day_int = day_int_days_ago(now, AI_EVENT_RETENTION_DAYS);
    let since_iso = format!(
        "{:04}-{:02}-{:02}",
        cutoff_day_int / 10_000,
        (cutoff_day_int / 100) % 100,
        cutoff_day_int % 100
    );
    let snap = pricing.snapshot();
    let mut errors = Vec::new();

    // 1. tm-core short-lived subprocess (pure local read-only).
    let mut tm_count = 0usize;
    let tm_res = run_tm_core_subprocess(
        data_dir,
        Some(&since_iso),
        &settings.disabled_local_tools,
        cancel,
        |batch| {
            for ev in batch.iter_mut() {
                if ev.pricing_tier != AI_TIER_REPORTED {
                    let (cost, tier) = snap.price_event(ev, 1.0);
                    ev.cost_usd = cost;
                    ev.pricing_tier = tier.to_string();
                    ev.pricing_version = Some(snap.version.clone());
                }
            }
            tm_count += db.upsert_events_and_state(batch, None, now)?;
            Ok(())
        },
    );
    match tm_res {
        Ok(total) => {
            let _ = db.upsert_source_state(&AiSourceStatusRow {
                source_id: "tm-core".to_string(),
                source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
                cursor_text: String::new(),
                last_sync_ts: now,
                last_ok_ts: now,
                last_error: None,
                event_count: total as i64,
            });
        }
        Err(err) => {
            let _ = db.upsert_source_state(&AiSourceStatusRow {
                source_id: "tm-core".to_string(),
                source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
                cursor_text: String::new(),
                last_sync_ts: now,
                last_ok_ts: 0,
                last_error: Some(err.clone()),
                event_count: tm_count as i64,
            });
            errors.push(err);
        }
    }

    // 2. Piwin standalone read-only SQLite adapter (unless disabled).
    if !settings.disabled_local_tools.iter().any(|t| t == "piwin") && !cancel.load(Ordering::Acquire) {
        let prev_cursor = db
            .get_source_state("piwin")
            .ok()
            .flatten()
            .and_then(|s| s.cursor_text.parse::<i64>().ok())
            .unwrap_or(0);
        let cutoff_ms = now.saturating_sub(AI_EVENT_RETENTION_DAYS * 86_400) * 1000;
        let prev_count = db
            .get_source_state("piwin")
            .ok()
            .flatten()
            .map(|s| s.event_count)
            .unwrap_or(0);

        match scan_piwin_usage_db(prev_cursor, cutoff_ms, cancel, |batch| {
            for ev in batch.iter_mut() {
                if ev.pricing_tier != AI_TIER_REPORTED {
                    let (cost, tier) = snap.price_event(ev, 1.0);
                    ev.cost_usd = cost;
                    ev.pricing_tier = tier.to_string();
                    ev.pricing_version = Some(snap.version.clone());
                }
            }
            let _ = db.upsert_events_and_state(batch, None, now)?;
            Ok(())
        }) {
            Ok((added, max_seq)) => {
                let _ = db.upsert_source_state(&AiSourceStatusRow {
                    source_id: "piwin".to_string(),
                    source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
                    cursor_text: max_seq.to_string(),
                    last_sync_ts: now,
                    last_ok_ts: now,
                    last_error: None,
                    event_count: prev_count.saturating_add(added as i64),
                });
            }
            Err(err) => {
                let _ = db.upsert_source_state(&AiSourceStatusRow {
                    source_id: "piwin".to_string(),
                    source_kind: AI_SOURCE_LOCAL_TOOL.to_string(),
                    cursor_text: prev_cursor.to_string(),
                    last_sync_ts: now,
                    last_ok_ts: 0,
                    last_error: Some(err.clone()),
                    event_count: prev_count,
                });
                errors.push(err);
            }
        }
    }

    // 3. Enabled custom domain NewAPI log syncs (never runs in OfflineTableOnly mode).
    if settings.pricing_mode != PricingUpdateMode::OfflineTableOnly && !cancel.load(Ordering::Acquire) {
        let secrets = AiSecrets::load(data_dir);
        let effective_proxy = if settings.use_cicada_proxy_for_ai {
            proxy_url
        } else {
            None
        };
        for cfg in &settings.custom_domains {
            if !cfg.enabled || cfg.adapter != CustomDomainAdapter::NewApiLog {
                continue;
            }
            let Some(token) = secrets.get(&cfg.id) else {
                continue;
            };
            let sid = domain_source_id(&cfg.id);
            let existing = db.get_source_state(&sid).ok().flatten();
            match sync_newapi_domain(cfg, token, existing.as_ref(), effective_proxy) {
                Ok(res) => {
                    if let Err(e) = db.upsert_events_and_state(&res.events, Some(&res.state), now) {
                        errors.push(e);
                    }
                }
                Err(err) => {
                    let mut st = existing.unwrap_or(AiSourceStatusRow {
                        source_id: sid,
                        source_kind: AI_SOURCE_CUSTOM_DOMAIN_API.to_string(),
                        ..Default::default()
                    });
                    st.last_sync_ts = now;
                    st.last_error = Some(err.clone());
                    let _ = db.upsert_source_state(&st);
                    errors.push(err);
                }
            }
        }
    }

    // Reprice any stale rows left over from previous interrupted pricing refreshes.
    reprice_all_stale(db, pricing, settings, cancel);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

fn sync_single_domain(
    data_dir: &PathBuf,
    db: &mut AiDb,
    cfg: &CustomAiDomainConfig,
    settings: &AiSettings,
    proxy_url: Option<&str>,
    shared: &Arc<AiSharedState>,
    waker: &Waker,
) {
    let secrets = AiSecrets::load(data_dir);
    let Some(token) = secrets.get(&cfg.id) else {
        if let Ok(mut g) = shared.locked.lock() {
            g.last_error = Some("缺少站点访问令牌".to_string());
        }
        shared.revision.fetch_add(1, Ordering::Release);
        waker.wake();
        return;
    };
    let effective_proxy = if settings.use_cicada_proxy_for_ai {
        proxy_url
    } else {
        None
    };
    let sid = domain_source_id(&cfg.id);
    let existing = db.get_source_state(&sid).ok().flatten();
    let now = now_unix_secs();
    match sync_newapi_domain(cfg, token, existing.as_ref(), effective_proxy) {
        Ok(res) => {
            let _ = db.upsert_events_and_state(&res.events, Some(&res.state), now);
            if let Ok(mut g) = shared.locked.lock() {
                g.last_error = res.state.last_error.clone();
            }
        }
        Err(err) => {
            let mut st = existing.unwrap_or(AiSourceStatusRow {
                source_id: sid,
                source_kind: AI_SOURCE_CUSTOM_DOMAIN_API.to_string(),
                ..Default::default()
            });
            st.last_sync_ts = now;
            st.last_error = Some(err.clone());
            let _ = db.upsert_source_state(&st);
            if let Ok(mut g) = shared.locked.lock() {
                g.last_error = Some(err);
            }
        }
    }
}

fn reprice_all_stale(
    db: &mut AiDb,
    pricing: &PricingEngine,
    _settings: &AiSettings,
    stop_flag: &AtomicBool,
) {
    let snap = pricing.snapshot();
    let now = now_unix_secs();
    while !stop_flag.load(Ordering::Acquire) {
        let Ok((updated, remaining)) = db.reprice_stale_events(&snap.version, now, REPRICE_BATCH_SIZE, |ev| {
            snap.price_event(ev, 1.0)
        }) else {
            break;
        };
        if updated == 0 || remaining == 0 {
            break;
        }
    }
}

fn refresh_shared_view(
    data_dir: &PathBuf,
    db: &AiDb,
    settings: &AiSettings,
    pricing: &PricingEngine,
    range: AiTimeRange,
    selected_day: Option<i32>,
    shared: &Arc<AiSharedState>,
    waker: &Waker,
) {
    let now = now_unix_secs();
    let local_ledger = db
        .query_ledger(AI_SOURCE_LOCAL_TOOL, range, selected_day, now)
        .unwrap_or_default();
    let domain_ledger = db
        .query_ledger(AI_SOURCE_CUSTOM_DOMAIN_API, range, selected_day, now)
        .unwrap_or_default();
    let source_states = db.list_source_states().unwrap_or_default();
    let pricing_meta = db.list_pricing_meta().unwrap_or_default();

    let domain_traffic = if !settings.custom_domains.is_empty() {
        TrafficDb::open(data_dir)
            .ok()
            .and_then(|tdb| tdb.query_custom_domain_traffic(&settings.custom_domains, range, now).ok())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let reconcile = if settings.experimental_reconcile {
        let start_day = day_int_days_ago(now, range.lookback_days());
        let end_day = crate::contracts::local_day_int(now);
        let local_ev = db
            .query_events_for_range(AI_SOURCE_LOCAL_TOOL, start_day, end_day)
            .unwrap_or_default();
        let dom_ev = db
            .query_events_for_range(AI_SOURCE_CUSTOM_DOMAIN_API, start_day, end_day)
            .unwrap_or_default();
        let aliases = db.load_reconcile_aliases().unwrap_or_default();
        let decisions = db.load_reconcile_decisions().unwrap_or_default();
        let incomplete = source_states.iter().any(|s| s.last_error.is_some());
        Some(compute_reconcile_report(
            &local_ev,
            &dom_ev,
            &aliases,
            &decisions,
            &ReconcileParams {
                before_secs: settings.reconcile_before_secs,
                after_secs: settings.reconcile_after_secs,
                end_align_secs: crate::contracts::DEFAULT_AI_RECONCILE_END_ALIGN_SECS,
            },
            incomplete,
        ))
    } else {
        None
    };

    let pricing_version = pricing.snapshot().version.clone();
    if let Ok(mut g) = shared.locked.lock() {
        g.local_ledger = local_ledger;
        g.domain_ledger = domain_ledger;
        g.domain_traffic = domain_traffic;
        g.source_states = source_states;
        g.pricing_meta = pricing_meta;
        g.reconcile = reconcile;
        g.last_pricing_version = pricing_version;
    }
    shared.revision.fetch_add(1, Ordering::Release);
    waker.wake();
}
