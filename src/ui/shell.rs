use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpui::raw_window_handle::HasWindowHandle;
use cpui::{
    App, AppControl, Bitmap, Key, Options, Scrollbar, Shortcut, Style, Tone, Ui, Waker, Window,
};
use cpui_icons::IconName;

use crate::ai::{AiCommand, AiSharedState, AiWorkerHandle};
use crate::config::profiles::{fetch_and_write_subscription, refresh_and_write_profile};
use crate::config::{
    default_clash_verge_dir, detect_clash_sources, import_from_clash_source,
    import_local_yaml_file, inspect_clash_dir, validate_runtime_config, ProfileStore,
};
use crate::contracts::{
    default_data_dir, format_bytes, format_rate, now_unix_secs, AiDomainTrafficSummary,
    AiLedgerSnapshot, AiPricingMetaRow, AiReconcileReport, AiSourceStatusRow, AppDetailData,
    AppRankingRow, ClashClientKind, CustomFontEntry, DelayStatus, KernelState, LiveRates,
    PanelStyle, ProfileEntry, ProxiesSnapshot, ProxyMode, TimelineData, VergeImportReport,
    APP_ID, APP_NAME,
};
use crate::mihomo::lifecycle::{
    detect_or_start_kernel_lazy, find_mihomo_binary, wait_for_cicada_socket, DetectedKernel,
    ManagedChild,
};
use crate::mihomo::{
    CollectorCommand, CollectorHandle, CollectorSharedState, ControllerEndpoint, MihomoApi,
};
use crate::platform::instance::{
    acquire_single_instance, AcquireOutcome, InstanceCommand, SingleInstanceGuard,
};
use crate::platform::{self, PlatformTray, TrayEvent, TrayStatus};
use crate::storage::fonts::{
    build_font_set, delete_custom_font, import_custom_font, list_custom_fonts,
};
use crate::storage::settings::ensure_private_dir;
use crate::storage::{AiSecrets, AppSettings, TrafficDb};
use crate::ui::ai_view::{render_ai_view, AiAction, AiViewState};
use crate::ui::connections_view::{
    render_connections_view, ConnectionsAction, ConnectionsViewState,
};
use crate::ui::onboarding_view::{
    render_onboarding_view, OnboardingAction, OnboardingState, OnboardingStep, SourceChoice,
};
use crate::ui::popover_view::{
    render_popover_view, PopoverAction, PopoverTab, PopoverViewState,
};
use crate::ui::profiles_view::{render_profiles_view, ProfilesAction, ProfilesViewState};
use crate::ui::proxy_view::{render_proxy_view, ProxyAction, ProxyViewState};
use crate::ui::settings_view::{
    render_settings_view, SettingsAction, SettingsSection, SettingsViewState,
};
use crate::ui::theme::{
    palette_for_style, themes_for_style, HEADER_HEIGHT, MAIN_HEIGHT, MAIN_MIN_HEIGHT,
    MAIN_MIN_WIDTH, MAIN_WIDTH, POPOVER_HEIGHT, POPOVER_WIDTH, RADIUS_POPOVER,
    SIDEBAR_COLLAPSED_WIDTH, SIDEBAR_WIDTH,
};
use crate::ui::traffic_view::{render_traffic_view, TrafficAction, TrafficViewState};
use crate::ui::widgets::{cicada_mark, hairline_divider, status_dot};
use crate::updater::{
    apply_prepared_update, check_latest_release, download_and_prepare_update, InstallOutcome,
    UpdateCheckOutcome, UpdateRelease, CURRENT_VERSION, UPDATE_CHECK_STARTUP_DELAY_SECS,
};

const POPOVER_WINDOW_KEY: &str = "tray_popover";
const UPDATE_DIALOG_KEY: &str = "cicada-update";
const DELAY_TEST_CONCURRENCY: usize = 8;
const BG_THREAD_STACK_BYTES: usize = 256 * 1024;
const OPACITY_SAVE_DEBOUNCE_MS: u64 = 250;
const ICON_SIZE_PX: u32 = 44;

#[cfg(target_os = "macos")]
const MOD_KEY: &str = "⌘";
#[cfg(not(target_os = "macos"))]
const MOD_KEY: &str = "Ctrl+";

#[cfg(not(target_os = "macos"))]
fn app_window_icon() -> Option<Bitmap> {
    static ICON: std::sync::OnceLock<Option<Bitmap>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| Bitmap::from_png(crate::platform::tray_icon::APP_ICON_PNG).ok())
        .clone()
}

fn spawn_bg(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = thread::Builder::new()
        .name(name.to_string())
        .stack_size(BG_THREAD_STACK_BYTES)
        .spawn(f);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum NavTab {
    Traffic,
    AiUsage,
    Connections,
    #[default]
    Proxies,
    Profiles,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSubNav {
    None,
    Appearance,
    Ai,
    General,
}

fn suspend_tun(
    endpoint: Option<ControllerEndpoint>,
    profiles: Option<&ProfileStore>,
) -> Result<(), String> {
    let live = if let Some(ep) = endpoint {
        let api = MihomoApi::new(ep);
        match api.get_config_state() {
            Ok((_, false, _)) => Ok(()),
            _ => api.set_tun_enabled(false),
        }
    } else {
        Ok(())
    };
    if let Some(store) = profiles.filter(|p| p.runtime_config_path().is_file()) {
        store.update_runtime_tun(false)?;
    }
    live
}

enum BgMessage {
    KernelDetected {
        detected: Option<DetectedKernel>,
        show_toast: bool,
        after_tun_install: bool,
    },
    ProxiesLoaded(Result<ProxiesSnapshot, String>),
    DelayTested {
        node: String,
        result: Result<u32, String>,
    },
    IconReady {
        app_id: i64,
        bitmap: Bitmap,
    },
    ProfileAdded(Result<ProfileEntry, String>),
    ProfileRefreshed(Result<ProfileEntry, String>),
    ProfileActivated {
        result: Result<(), String>,
        need_connect_kernel: bool,
    },
    ClashImported(Result<VergeImportReport, String>),
    LocalProfileImported(Result<ProfileEntry, String>),
    SystemProxyUpdated {
        enabled: bool,
        tun_error: Option<String>,
        result: Result<(), String>,
    },
    TunUpdated {
        enabled: bool,
        remember: bool,
        result: Result<(), String>,
    },
    TunInstalled {
        result: Result<(), String>,
    },
    TunUninstalled {
        result: Result<(), String>,
    },
    Toast(String),
    ConfigState(ControllerEndpoint, Result<(ProxyMode, bool), String>),
    RunStartupUpdateCheck,
    UpdateChecked {
        manual: bool,
        result: Result<UpdateCheckOutcome, String>,
    },
    UpdateDownloadProgress {
        downloaded: u64,
        total: u64,
    },
    UpdateInstallStage,
    UpdateInstallFinished(Result<InstallOutcome, String>),
}

#[derive(Debug, Clone, Default)]
struct UpdateUiState {
    checking: bool,
    checked_once: bool,
    available: Option<UpdateRelease>,
    downloading: bool,
    downloaded_bytes: u64,
    total_bytes: u64,
    installing: bool,
    error: Option<String>,
}

pub struct CicadaApp {
    data_dir: PathBuf,
    settings: AppSettings,
    custom_fonts: Vec<CustomFontEntry>,
    profiles: ProfileStore,
    db: Option<TrafficDb>,
    kernel_state: KernelState,
    endpoint: Option<ControllerEndpoint>,
    managed_child: Option<ManagedChild>,
    proxy_job: Option<thread::JoinHandle<()>>,
    pending_master: Option<bool>,
    collector: Option<CollectorHandle>,
    collector_shared: Option<Arc<CollectorSharedState>>,
    ai_worker: Option<AiWorkerHandle>,
    ai_shared: Option<Arc<AiSharedState>>,
    ai_secrets: AiSecrets,
    ai_last_rev: u64,
    ai_local_ledger: AiLedgerSnapshot,
    ai_domain_ledger: AiLedgerSnapshot,
    ai_domain_traffic: Vec<AiDomainTrafficSummary>,
    ai_source_states: Vec<AiSourceStatusRow>,
    ai_pricing_meta: Vec<AiPricingMetaRow>,
    ai_reconcile: Option<AiReconcileReport>,
    ai_last_error: Option<String>,
    tray: Option<PlatformTray>,
    instance_guard: Option<SingleInstanceGuard>,
    ipc_rx: Option<Receiver<InstanceCommand>>,
    bg_tx: Sender<BgMessage>,
    bg_rx: Receiver<BgMessage>,
    icon_tx: Option<Sender<(i64, String)>>,
    waker: Waker,
    initialized: bool,
    window_open: bool,
    main_configured: bool,
    titlebar_metrics: Option<(f32, f32, f32)>,
    last_win_size: (f32, f32),
    pending_reopen_main: Option<NavTab>,
    pending_relaunch_appearance: bool,
    pending_quit: bool,
    pending_close_main: bool,
    cleaned_up: bool,
    dock_visible: Option<bool>,
    kernel_connecting: bool,
    last_sent_ui_active: Option<bool>,
    last_sent_live_conns: Option<bool>,
    cached_tun_installed: bool,
    cached_has_verge: bool,
    opacity_save_due: Option<Instant>,

    // Popover window state
    popover_open: bool,
    popover_configured: bool,
    popover_saw_focus: bool,
    popover_state: PopoverViewState,

    // Runtime state
    tab: NavTab,
    sidebar_collapsed: bool,
    settings_menu_open: bool,
    mode: ProxyMode,
    sys_proxy: bool,
    tun_enabled: bool,
    proxies: ProxiesSnapshot,
    proxies_rev: u64,
    timeline: TimelineData,
    ranking: Vec<AppRankingRow>,
    detail: Option<AppDetailData>,
    icons: HashMap<i64, Bitmap>,
    icons_requested: HashSet<i64>,
    last_data_rev: u64,
    last_tray_connected: Option<bool>,
    last_tray_update: Instant,
    pending_toast: Option<(String, Tone)>,
    update_state: UpdateUiState,
    pending_open_update_dialog: bool,

    // Per-view states
    onboarding_active: bool,
    onboarding_state: OnboardingState,
    traffic_state: TrafficViewState,
    ai_state: AiViewState,
    proxy_state: ProxyViewState,
    connections_state: ConnectionsViewState,
    profiles_state: ProfilesViewState,
    settings_state: SettingsViewState,
}

impl CicadaApp {
    fn new(
        data_dir: PathBuf,
        instance_guard: Option<SingleInstanceGuard>,
        start_appearance: bool,
        start_onboarding: bool,
    ) -> Self {
        let mut settings = AppSettings::load(&data_dir);
        let ai_secrets = AiSecrets::load(&data_dir);
        let custom_fonts = list_custom_fonts(&data_dir);
        let profiles = ProfileStore::load(&data_dir);
        let (bg_tx, bg_rx) = mpsc::channel();
        let sys_proxy = platform::is_system_proxy_enabled().unwrap_or(settings.system_proxy_enabled);
        settings.system_proxy_enabled = sys_proxy;
        let cached_tun_installed = platform::tun_service_installed();
        let cached_has_verge = default_clash_verge_dir().is_some();
        let onboarding_active = start_onboarding
            || (!start_appearance
                && !settings.onboarding_completed
                && profiles.entries().is_empty()
                && settings.active_profile_id.is_none());
        let onboarding_state = if onboarding_active {
            OnboardingState::with_detected(detect_clash_sources(), false)
        } else {
            OnboardingState::default()
        };

        Self {
            data_dir,
            sys_proxy,
            tun_enabled: false,
            settings,
            custom_fonts,
            profiles,
            // Opened lazily on demand and dropped when all windows are hidden.
            db: None,
            kernel_state: KernelState::Disconnected,
            endpoint: None,
            managed_child: None,
            proxy_job: None,
            pending_master: None,
            collector: None,
            collector_shared: None,
            ai_worker: None,
            ai_shared: None,
            ai_secrets,
            ai_last_rev: 0,
            ai_local_ledger: AiLedgerSnapshot::default(),
            ai_domain_ledger: AiLedgerSnapshot::default(),
            ai_domain_traffic: Vec::new(),
            ai_source_states: Vec::new(),
            ai_pricing_meta: Vec::new(),
            ai_reconcile: None,
            ai_last_error: None,
            tray: None,
            instance_guard,
            ipc_rx: None,
            bg_tx,
            bg_rx,
            icon_tx: None,
            waker: Waker::new(|| {}),
            initialized: false,
            window_open: false,
            main_configured: false,
            titlebar_metrics: None,
            last_win_size: (0.0, 0.0),
            pending_reopen_main: None,
            pending_relaunch_appearance: false,
            pending_quit: false,
            pending_close_main: false,
            cleaned_up: false,
            dock_visible: None,
            kernel_connecting: false,
            last_sent_ui_active: None,
            last_sent_live_conns: None,
            cached_tun_installed,
            cached_has_verge,
            opacity_save_due: None,
            popover_open: false,
            popover_configured: false,
            popover_saw_focus: false,
            popover_state: PopoverViewState::default(),
            tab: if start_appearance {
                NavTab::Settings
            } else {
                NavTab::Proxies
            },
            sidebar_collapsed: false,
            settings_menu_open: true,
            mode: ProxyMode::Rule,
            proxies: ProxiesSnapshot::default(),
            proxies_rev: 0,
            timeline: TimelineData::default(),
            ranking: Vec::new(),
            detail: None,
            icons: HashMap::new(),
            icons_requested: HashSet::new(),
            last_data_rev: 0,
            last_tray_connected: None,
            last_tray_update: Instant::now() - Duration::from_secs(10),
            pending_toast: None,
            update_state: UpdateUiState::default(),
            pending_open_update_dialog: false,
            onboarding_active,
            onboarding_state,
            traffic_state: TrafficViewState::default(),
            ai_state: AiViewState::default(),
            proxy_state: ProxyViewState::default(),
            connections_state: ConnectionsViewState::default(),
            profiles_state: ProfilesViewState::default(),
            settings_state: SettingsViewState {
                section: SettingsSection::Appearance,
                ..Default::default()
            },
        }
    }

    fn popover_window() -> Window {
        Window::named(POPOVER_WINDOW_KEY)
    }

    fn main_window_options(&self) -> Options {
        let is_glass = self.settings.panel_style == PanelStyle::LiquidGlass;
        let (light, dark) = themes_for_style(
            self.settings.theme_mode,
            self.settings.accent_preset,
            self.settings.panel_style,
        );
        #[allow(unused_mut)]
        let mut opts = Options::new(APP_NAME)
            .size(MAIN_WIDTH, MAIN_HEIGHT)
            .min_size(MAIN_MIN_WIDTH, MAIN_MIN_HEIGHT)
            .transparent(is_glass)
            .focused(true)
            .themes(light, dark);
        #[cfg(target_os = "macos")]
        {
            opts = opts.integrated_title_bar(true);
        }
        #[cfg(not(target_os = "macos"))]
        {
            opts = opts.decorations(false);
            if let Some(icon) = app_window_icon() {
                opts = opts.icon(icon);
            }
        }
        opts
    }

    fn init_runtime(&mut self, app: &mut AppControl<'_>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.waker = app.waker();

        let (ipc_tx, ipc_rx) = mpsc::channel();
        self.ipc_rx = Some(ipc_rx);
        if let Some(guard) = self.instance_guard.as_mut() {
            guard.start_listener(
                move |cmd| {
                    let _ = ipc_tx.send(cmd);
                },
                self.waker.clone(),
            );
        }

        // Start collector handle early and run kernel detection asynchronously so the first window
        // paints instantaneously instead of blocking on external socket probes / sidecar startup.
        self.start_or_switch_collector(None);
        self.spawn_connect_or_start_kernel(false, false);

        self.open_main_window(app);

        let status = self.current_tray_status();
        self.tray = PlatformTray::install(self.waker.clone(), &status).ok();

        if self.settings.auto_check_updates {
            let tx = self.bg_tx.clone();
            let waker = self.waker.clone();
            spawn_bg("cicada-upd-timer", move || {
                thread::sleep(Duration::from_secs(UPDATE_CHECK_STARTUP_DELAY_SECS));
                let _ = tx.send(BgMessage::RunStartupUpdateCheck);
                waker.wake();
            });
        }
    }

    fn spawn_update_check(&mut self, manual: bool) {
        if self.update_state.checking {
            return;
        }
        self.update_state.checking = true;
        self.update_state.checked_once = true;
        self.update_state.error = None;
        let proxy_port = self.active_proxy_port();
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        let _ = thread::Builder::new()
            .name("cicada-updater".to_string())
            .spawn(move || {
                let result = check_latest_release(proxy_port);
                let _ = tx.send(BgMessage::UpdateChecked { manual, result });
                waker.wake();
            });
    }

    fn spawn_download_and_install_update(&mut self) {
        if self.update_state.downloading || self.update_state.installing {
            return;
        }
        let Some(release) = self.update_state.available.clone() else {
            return;
        };
        self.update_state.downloading = true;
        self.update_state.installing = false;
        self.update_state.downloaded_bytes = 0;
        self.update_state.total_bytes = release.asset.as_ref().map(|a| a.size).unwrap_or(0);
        self.update_state.error = None;

        let data_dir = self.data_dir.clone();
        let proxy_port = self.active_proxy_port();
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        let _ = thread::Builder::new()
            .name("cicada-upd-dl".to_string())
            .spawn(move || {
                let tx_prog = tx.clone();
                let waker_prog = waker.clone();
                let prepared = download_and_prepare_update(
                    &release,
                    &data_dir,
                    proxy_port,
                    |downloaded, total| {
                        let _ = tx_prog
                            .send(BgMessage::UpdateDownloadProgress { downloaded, total });
                        waker_prog.wake();
                    },
                );
                let result = match prepared {
                    Ok(pkg) => {
                        let _ = tx.send(BgMessage::UpdateInstallStage);
                        waker.wake();
                        apply_prepared_update(&pkg)
                    }
                    Err(err) => Err(err),
                };
                let _ = tx.send(BgMessage::UpdateInstallFinished(result));
                waker.wake();
            });
    }

    fn set_dock_visible(&mut self, visible: bool) {
        if self.dock_visible == Some(visible) {
            return;
        }
        self.dock_visible = Some(visible);
        platform::set_dock_visible(visible);
    }

    fn spawn_connect_or_start_kernel(&mut self, show_toast: bool, after_tun_install: bool) {
        if self.proxy_job.is_some() || self.kernel_connecting {
            return;
        }
        self.kernel_connecting = true;
        let data_dir = self.data_dir.clone();
        let settings = self.settings.clone();
        let profiles = self.profiles.clone();
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        spawn_bg("cicada-kernel", move || {
            let detected = detect_or_start_kernel_lazy(&data_dir, &settings, || {
                settings
                    .active_profile_id
                    .as_deref()
                    .and_then(|id| profiles.build_runtime_config(id, &settings).ok())
                    .or_else(|| {
                        profiles
                            .update_runtime_tun(settings.effective_tun())
                            .ok()
                            .map(|_| profiles.runtime_config_path())
                    })
                    .unwrap_or_default()
            });
            let _ = tx.send(BgMessage::KernelDetected {
                detected,
                show_toast,
                after_tun_install,
            });
            waker.wake();
        });
    }

    fn apply_detected_kernel(
        &mut self,
        detected: Option<DetectedKernel>,
        show_toast: bool,
        after_tun_install: bool,
    ) {
        self.kernel_connecting = false;
        self.cached_tun_installed = platform::tun_service_installed();
        if let Some(detected) = detected {
            self.endpoint = Some(detected.endpoint.clone());
            self.kernel_state = detected.state;
            if detected.child.is_some() {
                self.managed_child = detected.child;
            }
            self.start_or_switch_collector(Some(detected.endpoint));
            if self.window_open || self.popover_open {
                self.spawn_refresh_proxies();
            }
            self.spawn_fetch_config_state();
        } else {
            self.endpoint = None;
            self.kernel_state = KernelState::Disconnected;
            self.tun_enabled = false;
            self.start_or_switch_collector(None);
        }

        if self.onboarding_active
            && self.onboarding_state.detected_sources.is_empty()
            && self.kernel_state.is_external()
        {
            self.onboarding_state.choice = SourceChoice::AttachOnly;
        }

        if show_toast {
            self.show_toast(self.kernel_state.short_label());
        }

        if after_tun_install && !self.kernel_state.is_tun_service() {
            self.tun_enabled = false;
            self.show_toast_tone("TUN 服务未就绪，请稍后重试", Tone::Danger);
        }
        self.refresh_tray();
    }

    fn start_or_switch_collector(&mut self, endpoint: Option<ControllerEndpoint>) {
        self.start_or_update_ai_worker();
        if let Some(ref handle) = self.collector {
            if let Some(ep) = endpoint {
                handle.send(CollectorCommand::SwitchEndpoint(ep));
            }
            return;
        }
        if let Ok(handle) = CollectorHandle::start(
            self.data_dir.clone(),
            endpoint,
            self.settings.sample_interval_ms,
            self.settings.show_tray_speed,
            self.waker.clone(),
        ) {
            self.collector_shared = Some(handle.shared());
            self.collector = Some(handle);
            self.last_sent_ui_active = None;
            self.last_sent_live_conns = None;
            self.sync_collector_ui_mode();
        }
    }

    fn active_proxy_port(&self) -> Option<u16> {
        (self.settings.system_proxy_enabled
            && self.kernel_state.is_connected()
            && self.settings.mixed_port > 0)
            .then_some(self.settings.mixed_port)
    }

    fn ai_proxy_url(&self) -> Option<String> {
        self.active_proxy_port()
            .map(|port| format!("http://127.0.0.1:{port}"))
    }

    fn start_or_update_ai_worker(&mut self) {
        let proxy_url = self.ai_proxy_url();
        if let Some(ref w) = self.ai_worker {
            w.send(AiCommand::UpdateConfig {
                settings: self.settings.ai.clone(),
                proxy_url,
            });
            return;
        }
        if let Ok(handle) = AiWorkerHandle::start(
            self.data_dir.clone(),
            self.settings.ai.clone(),
            proxy_url,
            self.waker.clone(),
        ) {
            handle.send(AiCommand::SetUiVisible(self.window_open));
            self.ai_shared = Some(handle.shared());
            self.ai_worker = Some(handle);
        }
    }

    fn sync_ai_snapshot_from_shared(&mut self) {
        let Some(ref shared) = self.ai_shared else {
            return;
        };
        let rev = shared.revision();
        if rev != self.ai_last_rev {
            self.ai_last_rev = rev;
            let (loc, dom, traf, states, meta, rec, err) = shared.snapshot();
            self.ai_local_ledger = loc;
            self.ai_domain_ledger = dom;
            self.ai_domain_traffic = traf;
            self.ai_source_states = states;
            self.ai_pricing_meta = meta;
            self.ai_reconcile = rec;
            self.ai_last_error = err;
            if let Some((_, res)) = shared.take_last_domain_test() {
                self.settings_state.domain_form.test_message = Some((res.ok, res.message));
            }
        }
    }

    fn sync_collector_ui_mode(&mut self) {
        if let Some(ref w) = self.ai_worker {
            let ai_visible = self.window_open
                || (self.popover_open && self.popover_state.tab == PopoverTab::Token);
            w.send(AiCommand::SetUiVisible(ai_visible));
        }
        let Some(ref c) = self.collector else {
            return;
        };
        let ui_active = self.window_open || self.popover_open;
        let live_conns = self.window_open && self.tab == NavTab::Connections;
        if self.last_sent_ui_active != Some(ui_active) {
            c.send(CollectorCommand::SetUiActive(ui_active));
            self.last_sent_ui_active = Some(ui_active);
        }
        if self.last_sent_live_conns != Some(live_conns) {
            c.send(CollectorCommand::SetLiveConnections(live_conns));
            self.last_sent_live_conns = Some(live_conns);
        }
    }

    fn current_tray_status(&self) -> TrayStatus {
        let (connected, rates) = self
            .collector_shared
            .as_ref()
            .map(|s| (s.is_connected(), s.live_rates()))
            .unwrap_or((self.kernel_state.is_connected(), LiveRates::default()));
        TrayStatus {
            mode: self.mode,
            system_proxy: self.sys_proxy,
            tun_enabled: self.tun_enabled,
            show_speed: self.settings.show_tray_speed,
            connected,
            main_window_open: self.window_open,
            rates,
        }
    }

    fn current_live_rates(&self) -> LiveRates {
        self.collector_shared
            .as_ref()
            .map(|s| s.live_rates())
            .unwrap_or_default()
    }

    fn current_conn_count(&self) -> usize {
        self.collector_shared
            .as_ref()
            .map(|s| s.active_conn_count())
            .unwrap_or(0)
    }

    fn ensure_db(&mut self) -> Option<&mut TrafficDb> {
        if self.db.is_none() {
            self.db = TrafficDb::open(&self.data_dir).ok();
        }
        self.db.as_mut()
    }

    fn bump_proxies_rev(&mut self) {
        self.proxies_rev = self.proxies_rev.wrapping_add(1).max(1);
        self.proxies.revision = self.proxies_rev;
    }

    fn flush_pending_opacity_save(&mut self) {
        if self.opacity_save_due.take().is_some() {
            let _ = self.settings.save(&self.data_dir);
        }
    }

    fn release_hidden_resources(&mut self) {
        if self.window_open || self.popover_open || self.pending_reopen_main.is_some() {
            return;
        }
        self.flush_pending_opacity_save();
        self.timeline = TimelineData::default();
        self.ranking.clear();
        self.ranking.shrink_to_fit();
        self.detail = None;
        self.icons.clear();
        self.icons.shrink_to_fit();
        self.icons_requested.clear();
        self.icons_requested.shrink_to_fit();
        self.proxies = ProxiesSnapshot::default();
        self.proxy_state.clear_cache();
        self.connections_state.clear_cache();
        self.onboarding_state.release_assets();
        // Drop the UI-side SQLite connection completely while hidden to reclaim page/stmt caches.
        self.db = None;
        if let Some(ref c) = self.collector {
            c.send(CollectorCommand::ShrinkMemory);
        }
        platform::release_memory_pressure();
    }

    fn open_main_window(&mut self, app: &mut AppControl<'_>) {
        self.set_dock_visible(true);
        self.window_open = true;
        self.main_configured = false;
        self.titlebar_metrics = None;
        self.sync_collector_ui_mode();
        if self.tab == NavTab::Traffic {
            self.reload_traffic_data();
        } else if self.tab == NavTab::Profiles {
            self.cached_has_verge = default_clash_verge_dir().is_some();
        } else if self.tab == NavTab::Settings {
            self.cached_tun_installed = platform::tun_service_installed();
        }
        if self.proxies.groups.is_empty() || self.tab == NavTab::Proxies {
            self.spawn_refresh_proxies();
        }
        app.open_window(Window::MAIN, self.main_window_options());
        self.refresh_tray();
    }

    fn open_popover(&mut self, app: &mut AppControl<'_>) {
        self.popover_open = true;
        self.popover_configured = false;
        self.popover_saw_focus = false;
        if self.popover_state.tab == PopoverTab::Traffic {
            self.reload_traffic_data();
        } else if self.popover_state.tab == PopoverTab::Token {
            if let Some(ref w) = self.ai_worker {
                w.send(AiCommand::RefreshSnapshot);
            }
        }
        if self.proxies.groups.is_empty() || self.popover_state.tab == PopoverTab::Proxies {
            self.spawn_refresh_proxies();
        }
        self.sync_collector_ui_mode();
        let (light, dark) = themes_for_style(
            self.settings.theme_mode,
            self.settings.accent_preset,
            self.settings.panel_style,
        );
        let mut opts = Options::new(APP_NAME)
            .size(POPOVER_WIDTH, POPOVER_HEIGHT)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(true)
            .themes(light, dark);
        if let Some((x, y)) = self
            .tray
            .as_ref()
            .and_then(|t| t.popover_origin(POPOVER_WIDTH as f64, POPOVER_HEIGHT as f64))
        {
            opts = opts.position(x as f32, y as f32);
        }
        app.open_window(Self::popover_window(), opts);
    }

    fn close_popover(&mut self, app: Option<&mut AppControl<'_>>) {
        if !self.popover_open {
            return;
        }
        self.popover_open = false;
        self.popover_configured = false;
        self.popover_saw_focus = false;
        self.sync_collector_ui_mode();
        if let Some(ctrl) = app {
            ctrl.close_window(Self::popover_window());
        }
        self.release_hidden_resources();
    }

    fn close_main_window(&mut self, app: Option<&mut AppControl<'_>>) {
        self.window_open = false;
        self.main_configured = false;
        self.titlebar_metrics = None;
        self.sync_collector_ui_mode();
        if let Some(ctrl) = app {
            ctrl.close_window(Window::MAIN);
        }
        self.release_hidden_resources();
        self.refresh_tray();
    }

    fn relaunch_for_font_change(&mut self, app: &mut AppControl<'_>) {
        let Ok(exe) = std::env::current_exe() else {
            self.show_toast_tone("无法定位当前程序，请手动重启以应用字体", Tone::Danger);
            return;
        };
        // Release single-instance lock so the replacement process can acquire it immediately.
        let _old_guard = self.instance_guard.take();
        drop(_old_guard);
        match Command::new(&exe).arg("--appearance").spawn() {
            Ok(_) => {
                self.quit_app(app);
            }
            Err(err) => {
                if let Ok(AcquireOutcome::Primary(g)) = acquire_single_instance(&self.data_dir) {
                    self.instance_guard = Some(g);
                }
                self.show_toast_tone(format!("重启应用失败: {err}"), Tone::Danger);
            }
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.pending_toast = Some((msg.into(), Tone::Neutral));
    }

    fn show_toast_tone(&mut self, msg: impl Into<String>, tone: Tone) {
        self.pending_toast = Some((msg.into(), tone));
    }

    fn reload_traffic_data(&mut self) {
        let range = self.traffic_state.range;
        let route_filter = self.traffic_state.route_filter;
        let selected_bucket = self.traffic_state.selected_bucket;
        let now = now_unix_secs();

        let (tl_res, rank_res) = {
            let Some(db) = self.ensure_db() else {
                return;
            };
            (
                db.query_timeline(range, route_filter, None, now),
                db.query_app_ranking(range, route_filter, selected_bucket, now),
            )
        };

        if let Ok(tl) = tl_res {
            self.timeline = tl;
        }
        if let Ok(rank) = rank_res {
            self.ranking = rank;
            let keep = self
                .traffic_state
                .selected_app_id
                .is_some_and(|id| self.ranking.iter().any(|r| r.app_id == id));
            if !keep {
                self.traffic_state.selected_app_id = self.ranking.first().map(|r| r.app_id);
            }
            self.ensure_icons_loaded();
        }
        self.reload_app_detail();
    }

    fn reload_app_detail(&mut self) {
        let Some(app_id) = self.traffic_state.selected_app_id else {
            self.detail = None;
            return;
        };
        let range = self.traffic_state.range;
        let route_filter = self.traffic_state.route_filter;
        let selected_bucket = self.traffic_state.selected_bucket;
        let Some(db) = self.ensure_db() else {
            self.detail = None;
            return;
        };
        self.detail = db
            .query_app_detail(app_id, range, route_filter, selected_bucket, now_unix_secs())
            .ok();
    }

    fn ensure_icon_worker(&mut self) -> &Sender<(i64, String)> {
        if self.icon_tx.is_none() {
            let (req_tx, req_rx) = mpsc::channel::<(i64, String)>();
            let bg_tx = self.bg_tx.clone();
            let waker = self.waker.clone();
            let cache_dir = self.data_dir.join("icons");
            let expected_rgba_len = (ICON_SIZE_PX as usize) * (ICON_SIZE_PX as usize) * 4;
            spawn_bg("cicada-icon-worker", move || {
                let mut dir_ready = false;
                while let Ok((app_id, app_key)) = req_rx.recv() {
                    let rgba_path = cache_dir.join(format!("{app_id}.rgba"));
                    if let Ok(rgba) = std::fs::read(&rgba_path) {
                        if rgba.len() == expected_rgba_len {
                            if let Some(bitmap) = Bitmap::from_rgba(ICON_SIZE_PX, ICON_SIZE_PX, rgba)
                            {
                                let _ = bg_tx.send(BgMessage::IconReady { app_id, bitmap });
                                waker.wake();
                                continue;
                            }
                        }
                    }

                    // Upgrade legacy `.png` cache in-place off the UI thread.
                    let png_path = cache_dir.join(format!("{app_id}.png"));
                    if let Ok(png_bytes) = std::fs::read(&png_path) {
                        if let Ok(bitmap) = Bitmap::from_png(&png_bytes) {
                            let (w, h) = bitmap.size();
                            if w == ICON_SIZE_PX && h == ICON_SIZE_PX {
                                let _ = std::fs::write(&rgba_path, bitmap.rgba());
                            }
                            let _ = bg_tx.send(BgMessage::IconReady { app_id, bitmap });
                            waker.wake();
                            continue;
                        }
                    }

                    // Direct RGBA extraction skips Objective-C PNG encoding and Rust PNG decoding.
                    if let Some(rgba) = platform::extract_app_icon_rgba(&app_key, ICON_SIZE_PX) {
                        if !dir_ready {
                            let _ = ensure_private_dir(&cache_dir);
                            dir_ready = true;
                        }
                        let _ = std::fs::write(&rgba_path, &rgba);
                        if let Some(bitmap) = Bitmap::from_rgba(ICON_SIZE_PX, ICON_SIZE_PX, rgba) {
                            let _ = bg_tx.send(BgMessage::IconReady { app_id, bitmap });
                            waker.wake();
                        }
                    }
                }
            });
            self.icon_tx = Some(req_tx);
        }
        self.icon_tx.as_ref().expect("icon worker initialized")
    }

    fn ensure_icons_loaded(&mut self) {
        let to_fetch: Vec<(i64, String)> = self
            .ranking
            .iter()
            .filter(|r| {
                r.category == "app"
                    && r.app_key.ends_with(".app")
                    && !self.icons.contains_key(&r.app_id)
                    && !self.icons_requested.contains(&r.app_id)
            })
            .map(|r| (r.app_id, r.app_key.clone()))
            .collect();

        if to_fetch.is_empty() {
            return;
        }
        for &(app_id, _) in &to_fetch {
            self.icons_requested.insert(app_id);
        }
        let tx = self.ensure_icon_worker().clone();
        for item in to_fetch {
            let _ = tx.send(item);
        }
    }

    fn spawn_refresh_proxies(&self) {
        let Some(ep) = self.endpoint.clone() else {
            return;
        };
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        spawn_bg("cicada-proxies", move || {
            let res = MihomoApi::new(ep).get_proxies();
            let _ = tx.send(BgMessage::ProxiesLoaded(res));
            waker.wake();
        });
    }

    fn spawn_fetch_config_state(&self) {
        let Some(ep) = self.endpoint.clone() else {
            return;
        };
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        spawn_bg("cicada-cfg-state", move || {
            let result = MihomoApi::new(ep.clone())
                .get_config_state()
                .map(|(mode, tun, _)| (mode, tun));
            let _ = tx.send(BgMessage::ConfigState(ep, result));
            waker.wake();
        });
    }

    fn spawn_test_node(&mut self, name: String) {
        let Some(ep) = self.endpoint.clone() else {
            return;
        };
        if let Some(n) = self.proxies.nodes.get_mut(name.as_str()) {
            if n.testing {
                return;
            }
            n.testing = true;
        }
        self.bump_proxies_rev();
        let test_url = self.settings.delay_test_url.clone();
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        spawn_bg("cicada-delay", move || {
            let result = MihomoApi::new(ep).test_proxy_delay(&name, &test_url);
            let _ = tx.send(BgMessage::DelayTested { node: name, result });
            waker.wake();
        });
    }

    fn spawn_test_group(&mut self, group_name: &str) {
        let Some(ep) = self.endpoint.clone() else {
            return;
        };
        let candidates: Vec<Arc<str>> = self
            .proxies
            .groups
            .iter()
            .find(|g| g.name == group_name)
            .map(|g| g.all.clone())
            .unwrap_or_default();
        let mut queue = Vec::new();
        for name in candidates {
            if let Some(n) = self.proxies.nodes.get_mut(name.as_ref()) {
                if !n.testing {
                    n.testing = true;
                    queue.push(name);
                }
            }
        }
        if queue.is_empty() {
            return;
        }
        self.bump_proxies_rev();
        let worker_count = DELAY_TEST_CONCURRENCY.min(queue.len());
        let shared_q = Arc::new(Mutex::new(std::collections::VecDeque::from(queue)));
        let test_url = self.settings.delay_test_url.clone();
        for _ in 0..worker_count {
            let q = Arc::clone(&shared_q);
            let ep_c = ep.clone();
            let url_c = test_url.clone();
            let tx = self.bg_tx.clone();
            let waker = self.waker.clone();
            spawn_bg("cicada-delay-w", move || {
                let api = MihomoApi::new(ep_c);
                loop {
                    let next = q.lock().ok().and_then(|mut g| g.pop_front());
                    let Some(name) = next else {
                        break;
                    };
                    let result = api.test_proxy_delay(&name, &url_c);
                    let _ = tx.send(BgMessage::DelayTested {
                        node: name.to_string(),
                        result,
                    });
                    waker.wake();
                }
            });
        }
    }

    fn select_proxy_node(&mut self, group: String, node: String) {
        let Some(ep) = self.endpoint.clone() else {
            return;
        };
        if let Some(g) = self.proxies.groups.iter_mut().find(|g| g.name == group) {
            g.now = node.clone();
        }
        self.bump_proxies_rev();
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        spawn_bg("cicada-select", move || {
            if let Err(err) = MihomoApi::new(ep).select_proxy(&group, &node) {
                let _ = tx.send(BgMessage::Toast(err));
                waker.wake();
            }
        });
    }

    fn set_mode(&mut self, mode: ProxyMode) {
        self.mode = mode;
        if let Some(ep) = self.endpoint.clone() {
            let tx = self.bg_tx.clone();
            let waker = self.waker.clone();
            spawn_bg("cicada-mode", move || {
                if let Err(err) = MihomoApi::new(ep).set_mode(mode) {
                    let _ = tx.send(BgMessage::Toast(err));
                    waker.wake();
                }
            });
        }
        self.refresh_tray();
    }

    fn toggle_system_proxy(&mut self, enable: bool) {
        self.sys_proxy = enable;
        if self.proxy_job.is_some() || self.kernel_connecting {
            self.pending_master = Some(enable);
            return;
        }
        let port = self.settings.mixed_port;
        let bypass = self.settings.bypass_domains.clone();
        let endpoint = self.endpoint.clone();
        let profiles = (!self.kernel_state.is_external()).then(|| self.profiles.clone());
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        self.proxy_job = Some(thread::spawn(move || {
            // Always try both operations. A dead kernel must not strand the OS proxy.
            let tun_error = if enable {
                None
            } else {
                suspend_tun(endpoint, profiles.as_ref()).err()
            };
            let result = if enable {
                platform::apply_system_proxy(port, &bypass)
            } else {
                platform::clear_system_proxy()
            }
            .and_then(|()| {
                if platform::is_system_proxy_enabled().is_some_and(|actual| actual != enable) {
                    Err("系统代理状态未生效".to_string())
                } else {
                    Ok(())
                }
            });
            let _ = tx.send(BgMessage::SystemProxyUpdated {
                enabled: enable,
                tun_error,
                result,
            });
            waker.wake();
        }));
    }

    fn apply_pending_master(&mut self) {
        if let Some(enable) = self.pending_master.take() {
            self.toggle_system_proxy(enable);
        }
    }

    fn toggle_tun(&mut self, enable: bool) {
        if !self.sys_proxy
            || !self.settings.system_proxy_enabled
            || self.proxy_job.is_some()
            || self.kernel_connecting
        {
            self.tun_enabled = self.sys_proxy && self.settings.effective_tun();
            self.refresh_tray();
            return;
        }
        self.apply_tun(enable, true);
    }

    fn apply_tun(&mut self, enable: bool, remember: bool) {
        if enable && !self.kernel_state.is_external() && !self.kernel_state.is_tun_service() {
            self.install_tun_service();
            return;
        }
        let Some(ep) = self.endpoint.clone() else {
            self.tun_enabled = false;
            self.show_toast_tone("未连接内核，无法切换 TUN", Tone::Danger);
            self.refresh_tray();
            return;
        };
        let profiles = (!self.kernel_state.is_external()).then(|| self.profiles.clone());
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        self.proxy_job = Some(thread::spawn(move || {
            let result = if !enable {
                suspend_tun(Some(ep), profiles.as_ref())
            } else if let Some(profiles) = profiles {
                let api = MihomoApi::new(ep);
                profiles.update_runtime_tun(true).and_then(|tun| {
                    api.enable_managed_tun(&tun).inspect_err(|_| {
                        let _ = api.set_tun_enabled(false);
                        let _ = profiles.update_runtime_tun(false);
                    })
                })
            } else {
                MihomoApi::new(ep).set_tun_enabled(true)
            };
            let _ = tx.send(BgMessage::TunUpdated {
                enabled: enable,
                remember,
                result,
            });
            waker.wake();
        }));
    }

    fn install_tun_service(&mut self) {
        if self.proxy_job.is_some() || self.kernel_connecting || self.kernel_state.is_external() {
            return;
        }
        let Some(bin) = find_mihomo_binary(&self.data_dir) else {
            self.tun_enabled = false;
            self.show_toast_tone("未找到 Mihomo 内核", Tone::Danger);
            return;
        };
        // Boot inactive. Only enable after the privileged service has been detected.
        let mut settings = self.settings.clone();
        settings.system_proxy_enabled = false;
        let cfg = settings
            .active_profile_id
            .as_deref()
            .map(|id| self.profiles.build_runtime_config(id, &settings))
            .unwrap_or_else(|| {
                self.profiles
                    .update_runtime_tun(false)
                    .map(|_| self.profiles.runtime_config_path())
            });
        let cfg = match cfg {
            Ok(path) => path,
            Err(err) => {
                self.tun_enabled = false;
                self.show_toast_tone(err, Tone::Danger);
                return;
            }
        };
        if let Some(mut c) = self.managed_child.take() {
            c.stop();
        }
        let data_dir = self.data_dir.clone();
        let tx = self.bg_tx.clone();
        let waker = self.waker.clone();
        self.proxy_job = Some(thread::spawn(move || {
            let result = if platform::tun_service_running() {
                Ok(())
            } else {
                platform::install_and_start_tun_service(&bin, &data_dir, &cfg)
            };
            if result.is_ok() {
                let _ = wait_for_cicada_socket();
            }
            let _ = tx.send(BgMessage::TunInstalled { result });
            waker.wake();
        }));
    }

    fn cleanup_on_exit(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;
        self.flush_pending_opacity_save();
        self.icon_tx = None;
        if let Some(job) = self.proxy_job.take() {
            let _ = job.join();
        }
        if !self.kernel_state.is_external() {
            let _ = suspend_tun(self.endpoint.clone(), Some(&self.profiles));
            if (self.sys_proxy || self.settings.system_proxy_enabled)
                && platform::clear_system_proxy().is_ok()
            {
                self.settings.system_proxy_enabled = false;
                let _ = self.settings.save(&self.data_dir);
            }
        }
        if let Some(mut c) = self.collector.take() {
            c.stop();
        }
        if let Some(mut w) = self.ai_worker.take() {
            w.stop();
        }
        if let Some(mut child) = self.managed_child.take() {
            child.stop();
        }
    }

    fn quit_app(&mut self, app: &mut AppControl<'_>) {
        self.cleanup_on_exit();
        app.quit();
    }

    fn refresh_tray(&mut self) {
        let status = self.current_tray_status();
        if let Some(ref tray) = self.tray {
            tray.update_status(&status);
        }
        self.last_tray_update = Instant::now();
    }

    fn drain_events(&mut self, app: &mut AppControl<'_>) {
        if self.pending_quit {
            self.pending_quit = false;
            self.quit_app(app);
            return;
        }

        if self.pending_relaunch_appearance {
            self.pending_relaunch_appearance = false;
            self.relaunch_for_font_change(app);
            return;
        }

        if self.pending_reopen_main.is_some() {
            if self.popover_open {
                self.close_popover(Some(app));
            }
            if self.window_open {
                self.close_main_window(Some(app));
                app.waker().wake();
            } else if let Some(tab) = self.pending_reopen_main.take() {
                self.tab = tab;
                self.open_main_window(app);
            }
        }

        if self.pending_close_main {
            self.pending_close_main = false;
            if self.window_open {
                self.close_main_window(Some(app));
            }
        }

        // Clicking the Dock icon (or reopening the .app) brings the main window to front.
        if app.reopened() {
            self.close_popover(Some(app));
            if app.windows().contains(&Window::MAIN) {
                self.set_dock_visible(true);
                app.focus_window(Window::MAIN);
            } else {
                self.open_main_window(app);
            }
        }

        let tray_events = self
            .tray
            .as_ref()
            .map(PlatformTray::drain_events)
            .unwrap_or_default();
        for ev in tray_events {
            match ev {
                TrayEvent::TogglePopover => {
                    if self.popover_open {
                        self.close_popover(Some(app));
                    } else {
                        self.open_popover(app);
                    }
                }
                TrayEvent::ToggleMainWindow => {
                    self.close_popover(Some(app));
                    if app.is_window_visible(Window::MAIN) {
                        self.close_main_window(Some(app));
                    } else {
                        self.open_main_window(app);
                    }
                }
                TrayEvent::OpenUpdate => {
                    self.close_popover(Some(app));
                    self.pending_open_update_dialog = true;
                    self.open_main_window(app);
                }
                TrayEvent::SetMode(m) => self.set_mode(m),
                TrayEvent::ToggleSystemProxy => self.toggle_system_proxy(!self.sys_proxy),
                TrayEvent::ToggleTun => self.toggle_tun(!self.tun_enabled),
                TrayEvent::Quit => self.quit_app(app),
            }
        }

        let mut show_req = false;
        if let Some(ref rx) = self.ipc_rx {
            while let Ok(cmd) = rx.try_recv() {
                if matches!(cmd, InstanceCommand::ShowMainWindow) {
                    show_req = true;
                }
            }
        }
        if show_req {
            self.close_popover(Some(app));
            self.open_main_window(app);
        }

        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BgMessage::KernelDetected {
                    detected,
                    show_toast,
                    after_tun_install,
                } => {
                    self.apply_detected_kernel(detected, show_toast, after_tun_install);
                    self.apply_pending_master();
                }
                BgMessage::ProxiesLoaded(Ok(mut snap)) => {
                    if self.window_open || self.popover_open {
                        // Preserve in-flight testing flags and recent timeout outcomes when
                        // Mihomo's `/proxies` history omits a failed probe.
                        for (name, node) in &mut snap.nodes {
                            if let Some(prev) = self.proxies.nodes.get(name.as_ref()) {
                                if prev.testing {
                                    node.testing = true;
                                }
                                if node.delay == DelayStatus::Untested
                                    && prev.delay != DelayStatus::Untested
                                {
                                    node.delay = prev.delay;
                                }
                            }
                        }
                        self.proxies_rev = self.proxies_rev.wrapping_add(1).max(1);
                        snap.revision = self.proxies_rev;
                        self.proxies = snap;
                    }
                }
                BgMessage::ProxiesLoaded(Err(err)) => {
                    self.show_toast_tone(err, Tone::Danger);
                }
                BgMessage::DelayTested { node, result } => {
                    if let Some(n) = self.proxies.nodes.get_mut(node.as_str()) {
                        n.testing = false;
                        n.delay = match result {
                            Ok(ms) if ms > 0 => DelayStatus::Ok(ms),
                            _ => DelayStatus::Timeout,
                        };
                        self.bump_proxies_rev();
                    }
                }
                BgMessage::IconReady { app_id, bitmap } => {
                    if self.window_open || self.popover_open {
                        self.icons.insert(app_id, bitmap);
                    }
                }
                BgMessage::ProfileAdded(Ok(entry)) => {
                    let id = entry.id.clone();
                    let name = entry.name.clone();
                    let _ = self.profiles.insert_or_replace_entry(entry);
                    self.settings.active_profile_id = Some(id);
                    let _ = self.settings.save(&self.data_dir);
                    if self.onboarding_active {
                        self.onboarding_state.busy = false;
                        self.onboarding_state.error = None;
                        self.onboarding_state.imported_single_name = Some(name);
                    }
                    self.show_toast_tone("订阅已导入", Tone::Success);
                }
                BgMessage::ProfileAdded(Err(err)) => {
                    if self.onboarding_active {
                        self.onboarding_state.busy = false;
                        self.onboarding_state.error = Some(err.clone());
                    }
                    self.show_toast_tone(err, Tone::Danger);
                }
                BgMessage::ProfileRefreshed(Ok(entry)) => {
                    let _ = self.profiles.insert_or_replace_entry(entry);
                    self.show_toast_tone("订阅已更新", Tone::Success);
                }
                BgMessage::ProfileRefreshed(Err(err)) => {
                    self.show_toast_tone(err, Tone::Danger);
                }
                BgMessage::ProfileActivated {
                    result,
                    need_connect_kernel,
                } => {
                    self.proxy_job = None;
                    match result {
                        Ok(()) => {
                            if need_connect_kernel {
                                self.spawn_connect_or_start_kernel(false, false);
                            } else {
                                self.spawn_refresh_proxies();
                                self.spawn_fetch_config_state();
                            }
                            self.show_toast_tone("配置已切换", Tone::Success);
                        }
                        Err(err) => self.show_toast_tone(err, Tone::Danger),
                    }
                    self.apply_pending_master();
                }
                BgMessage::ClashImported(Ok(report)) => {
                    self.profiles = ProfileStore::load(&self.data_dir);
                    if let Some(ref active_id) = report.active_profile_id {
                        if report.validated_ok != Some(false) {
                            self.settings.active_profile_id = Some(active_id.clone());
                        }
                    } else if self.settings.active_profile_id.is_none() {
                        self.settings.active_profile_id =
                            self.profiles.entries().first().map(|e| e.id.clone());
                    }
                    if let Some(ref bypass) = report.synced_bypass {
                        self.settings.bypass_domains = bypass.clone();
                    }
                    let _ = self.settings.save(&self.data_dir);
                    let mut msg = format!("已导入 {} 份配置", report.imported_profiles);
                    if report.copied_geo_dbs > 0 {
                        msg.push_str(&format!("、{} 个 Geo 库", report.copied_geo_dbs));
                    }
                    if report.validated_ok == Some(true) {
                        msg.push_str("（校验通过）");
                    } else if let Some(ref ve) = report.validation_error {
                        msg.push_str(&format!("（校验失败: {ve}）"));
                    }
                    let tone = if report.validated_ok == Some(false) {
                        Tone::Warning
                    } else {
                        Tone::Success
                    };
                    if self.onboarding_active {
                        self.onboarding_state.busy = false;
                        self.onboarding_state.error = None;
                        self.onboarding_state.import_report = Some(report);
                    }
                    self.show_toast_tone(msg, tone);
                }
                BgMessage::ClashImported(Err(err)) => {
                    if self.onboarding_active {
                        self.onboarding_state.busy = false;
                        self.onboarding_state.error = Some(err.clone());
                    }
                    self.show_toast_tone(err, Tone::Danger);
                }
                BgMessage::LocalProfileImported(Ok(entry)) => {
                    let id = entry.id.clone();
                    let name = entry.name.clone();
                    self.profiles = ProfileStore::load(&self.data_dir);
                    self.settings.active_profile_id = Some(id);
                    let _ = self.settings.save(&self.data_dir);
                    if self.onboarding_active {
                        self.onboarding_state.busy = false;
                        self.onboarding_state.error = None;
                        self.onboarding_state.imported_single_name = Some(name);
                    }
                    self.show_toast_tone("本地配置已导入", Tone::Success);
                }
                BgMessage::LocalProfileImported(Err(err)) => {
                    if self.onboarding_active {
                        self.onboarding_state.busy = false;
                        self.onboarding_state.error = Some(err.clone());
                    }
                    self.show_toast_tone(err, Tone::Danger);
                }
                BgMessage::SystemProxyUpdated {
                    enabled,
                    tun_error,
                    result,
                } => {
                    self.proxy_job = None;
                    if let Some(err) = tun_error {
                        self.show_toast_tone(format!("无法确认 TUN 已停用：{err}"), Tone::Danger);
                    } else if !enabled {
                        self.tun_enabled = false;
                    }
                    match result {
                        Ok(()) => {
                            self.sys_proxy = enabled;
                            self.settings.system_proxy_enabled = enabled;
                            let _ = self.settings.save(&self.data_dir);
                            self.start_or_update_ai_worker();
                            if self.pending_master.is_none() && self.settings.effective_tun() {
                                self.apply_tun(true, false);
                            }
                        }
                        Err(err) => {
                            self.sys_proxy = self.settings.system_proxy_enabled;
                            self.show_toast_tone(err, Tone::Danger);
                        }
                    }
                    self.apply_pending_master();
                    self.refresh_tray();
                }
                BgMessage::TunInstalled { result } => {
                    self.proxy_job = None;
                    match result {
                        Ok(()) => {
                            self.settings.tun_enabled = true;
                            let _ = self.settings.save(&self.data_dir);
                            self.cached_tun_installed = platform::tun_service_installed();
                            self.spawn_connect_or_start_kernel(false, true);
                        }
                        Err(err) => {
                            self.tun_enabled = false;
                            self.show_toast_tone(err, Tone::Danger);
                            self.spawn_connect_or_start_kernel(false, false);
                        }
                    }
                    self.refresh_tray();
                }
                BgMessage::TunUninstalled { result } => {
                    self.proxy_job = None;
                    match result {
                        Ok(()) => {
                            self.cached_tun_installed = false;
                            self.tun_enabled = false;
                            self.settings.tun_enabled = false;
                            let _ = self.settings.save(&self.data_dir);
                            self.show_toast("已卸载 TUN 服务");
                            self.spawn_connect_or_start_kernel(false, false);
                        }
                        Err(err) => self.show_toast_tone(err, Tone::Danger),
                    }
                    self.apply_pending_master();
                }
                BgMessage::TunUpdated {
                    enabled,
                    remember,
                    result,
                } => {
                    self.proxy_job = None;
                    match result {
                        Ok(()) => {
                            self.tun_enabled = enabled;
                            if remember {
                                self.settings.tun_enabled = enabled;
                                let _ = self.settings.save(&self.data_dir);
                            }
                        }
                        Err(err) => {
                            self.tun_enabled = !enabled;
                            self.show_toast_tone(err, Tone::Danger);
                        }
                    }
                    self.apply_pending_master();
                    self.refresh_tray();
                }
                BgMessage::Toast(text) => self.show_toast(text),
                BgMessage::ConfigState(ep, result) => {
                    if self.endpoint.as_ref() != Some(&ep) || self.proxy_job.is_some() {
                        continue;
                    }
                    let target = self.settings.effective_tun();
                    match result {
                        Ok((mode, tun)) => {
                            self.mode = mode;
                            self.tun_enabled = tun;
                            if !self.kernel_state.is_external()
                                && tun != target
                                && (!target || self.kernel_state.is_tun_service())
                            {
                                self.apply_tun(target, false);
                            }
                        }
                        Err(_) if !target && !self.kernel_state.is_external() => {
                            self.apply_tun(false, false)
                        }
                        Err(err) => self.show_toast_tone(err, Tone::Danger),
                    }
                    self.refresh_tray();
                }
                BgMessage::RunStartupUpdateCheck => {
                    if self.settings.auto_check_updates
                        && !self.update_state.checked_once
                        && !self.update_state.checking
                    {
                        self.spawn_update_check(false);
                    }
                }
                BgMessage::UpdateChecked { manual, result } => {
                    self.update_state.checking = false;
                    match result {
                        Ok(UpdateCheckOutcome::Available(release)) => {
                            let is_skipped = !manual
                                && self.settings.skipped_update_version.as_deref()
                                    == Some(release.version.as_str());
                            let ver = release.version.clone();
                            self.update_state.available = Some(release);
                            self.update_state.error = None;
                            if !is_skipped {
                                if manual {
                                    self.pending_open_update_dialog = true;
                                } else {
                                    platform::send_system_notification(
                                        "Cicada 有新版本可用",
                                        &format!("v{ver} 已发布，点击查看并更新"),
                                    );
                                    if self.window_open {
                                        self.show_toast(format!("发现新版本 v{ver}"));
                                    }
                                }
                            }
                        }
                        Ok(UpdateCheckOutcome::UpToDate { .. }) => {
                            self.update_state.available = None;
                            self.update_state.error = None;
                            if manual {
                                self.show_toast_tone(
                                    format!("当前已是最新版本 v{CURRENT_VERSION}"),
                                    Tone::Success,
                                );
                            }
                        }
                        Err(err) => {
                            self.update_state.error = Some(err.clone());
                            if manual {
                                self.show_toast_tone(err, Tone::Danger);
                            }
                        }
                    }
                }
                BgMessage::UpdateDownloadProgress { downloaded, total } => {
                    self.update_state.downloaded_bytes = downloaded;
                    self.update_state.total_bytes = total;
                }
                BgMessage::UpdateInstallStage => {
                    self.update_state.downloading = false;
                    self.update_state.installing = true;
                }
                BgMessage::UpdateInstallFinished(result) => {
                    self.update_state.downloading = false;
                    self.update_state.installing = false;
                    match result {
                        Ok(InstallOutcome::Restarting) => {
                            self.pending_quit = true;
                            self.waker.wake();
                        }
                        Ok(InstallOutcome::OpenedInstaller(msg)) => {
                            self.show_toast_tone(msg, Tone::Success);
                        }
                        Err(err) => {
                            self.update_state.error = Some(err.clone());
                            self.show_toast_tone(err, Tone::Danger);
                        }
                    }
                }
            }
        }

        if let Some(due) = self.opacity_save_due {
            if Instant::now() >= due {
                self.opacity_save_due = None;
                let _ = self.settings.save(&self.data_dir);
            }
        }

        let (rev, new_icons) = self
            .collector_shared
            .as_ref()
            .map(|s| (s.data_revision(), s.take_pending_icons()))
            .unwrap_or((self.last_data_rev, Vec::new()));

        if !new_icons.is_empty() && (self.window_open || self.popover_open) {
            self.ensure_icons_loaded();
        }
        if rev != self.last_data_rev {
            self.last_data_rev = rev;
            if (self.window_open && self.tab == NavTab::Traffic)
                || (self.popover_open && self.popover_state.tab == PopoverTab::Traffic)
            {
                self.reload_traffic_data();
            }
        }
        self.sync_ai_snapshot_from_shared();

        let live_connected = self
            .collector_shared
            .as_ref()
            .map(|s| s.is_connected())
            .unwrap_or(self.kernel_state.is_connected());
        let conn_changed = self.last_tray_connected != Some(live_connected);
        if conn_changed {
            self.last_tray_connected = Some(live_connected);
        }

        if conn_changed
            || (self.settings.show_tray_speed
                && self.last_tray_update.elapsed() >= Duration::from_millis(900))
        {
            self.refresh_tray();
        }

        // Hide the Dock icon once the main window is fully closed (unless mid-reopen for material switch),
        // keeping the top menu bar tray icon alive in the background.
        if !self.window_open
            && self.pending_reopen_main.is_none()
            && !app.windows().contains(&Window::MAIN)
        {
            self.set_dock_visible(false);
        }
    }

    fn apply_settings_update(&mut self, ui: &mut Ui<'_>) {
        self.opacity_save_due = None;
        let _ = self.settings.save(&self.data_dir);
        if let Some(ref c) = self.collector {
            c.send(CollectorCommand::SetSampleInterval(
                self.settings.sample_interval_ms,
            ));
            c.send(CollectorCommand::SetShowTraySpeed(
                self.settings.show_tray_speed,
            ));
        }
        self.start_or_update_ai_worker();
        let (light, dark) = themes_for_style(
            self.settings.theme_mode,
            self.settings.accent_preset,
            self.settings.panel_style,
        );
        ui.set_themes(light, dark);
        ui.set_zoom(self.settings.ui_scale_pct as f32 / 100.0);
        if let Ok(handle) = ui.window_handle() {
            platform::set_window_appearance(handle.as_raw(), self.settings.theme_mode);
            platform::set_window_opacity(handle.as_raw(), self.settings.active_opacity_alpha());
        }
        self.refresh_tray();
    }

    fn apply_find_process_mode(&mut self) {
        let _ = self.settings.save(&self.data_dir);
        if self.kernel_state.is_external() {
            self.show_toast("已保存（外连模式不修改外部内核规则）");
            return;
        }
        if let Some(ep) = self.endpoint.clone() {
            let fpm = if self.settings.find_process_always {
                "always"
            } else {
                "strict"
            };
            spawn_bg("cicada-fpm", move || {
                let _ = MihomoApi::new(ep).set_find_process_mode(fpm);
            });
        }
    }

    fn open_main_from_popover(&mut self, ui: &mut Ui<'_>, tab: NavTab) {
        self.tab = tab;
        if tab == NavTab::Settings {
            self.settings_state.section = SettingsSection::Appearance;
            self.settings_menu_open = true;
            self.cached_tun_installed = platform::tun_service_installed();
        } else if tab == NavTab::Profiles {
            self.cached_has_verge = default_clash_verge_dir().is_some();
        } else if tab == NavTab::Traffic {
            self.reload_traffic_data();
        }
        self.popover_open = false;
        self.popover_configured = false;
        self.popover_saw_focus = false;
        ui.close_window();
        self.set_dock_visible(true);
        self.window_open = true;
        self.main_configured = false;
        self.titlebar_metrics = None;
        ui.open_window(Window::MAIN, self.main_window_options());
        self.sync_collector_ui_mode();
        self.refresh_tray();
    }

    fn page_title(&self) -> &'static str {
        match self.tab {
            NavTab::Proxies => "代理",
            NavTab::Traffic => "流量",
            NavTab::AiUsage => "AI",
            NavTab::Connections => "连接",
            NavTab::Profiles => "配置",
            NavTab::Settings => self.settings_state.section.label(),
        }
    }

    fn render_popover_ui(&mut self, ui: &mut Ui<'_>) {
        if !self.popover_configured {
            if let Ok(handle) = ui.window_handle() {
                let is_glass = self.settings.panel_style == PanelStyle::LiquidGlass;
                platform::configure_popover_window(
                    handle.as_raw(),
                    RADIUS_POPOVER as f64,
                    self.settings.theme_mode,
                    is_glass,
                    self.settings.active_opacity_alpha(),
                );
                self.popover_configured = true;
            }
        }
        if ui.window_focused() {
            self.popover_saw_focus = true;
        } else if self.popover_saw_focus || ui.key_pressed(Key::Escape) {
            self.popover_open = false;
            self.popover_configured = false;
            self.popover_saw_focus = false;
            self.sync_collector_ui_mode();
            ui.close_window();
            self.release_hidden_resources();
            return;
        }

        let p = palette_for_style(
            ui.theme().is_dark(),
            self.settings.accent_preset,
            self.settings.panel_style,
        );
        let prev_pop_tab = self.popover_state.tab;
        let rates = self.current_live_rates();
        let conn_count = self.current_conn_count();

        let action = render_popover_view(
            ui,
            &mut self.popover_state,
            &self.proxies,
            &self.ranking,
            &self.icons,
            &mut self.mode,
            &mut self.sys_proxy,
            &mut self.tun_enabled,
            &mut self.settings.show_tray_speed,
            &self.kernel_state,
            rates,
            conn_count,
            self.settings.ai.enabled,
            &self.ai_local_ledger,
            self.ai_state.range,
            self.ai_state.selected_day,
            p,
        );

        if self.popover_state.tab != prev_pop_tab {
            self.sync_collector_ui_mode();
            if self.popover_state.tab == PopoverTab::Traffic {
                self.reload_traffic_data();
            } else if self.popover_state.tab == PopoverTab::Token {
                if let Some(ref w) = self.ai_worker {
                    w.send(AiCommand::RefreshSnapshot);
                }
            } else if self.popover_state.tab == PopoverTab::Proxies && self.proxies.groups.is_empty()
            {
                self.spawn_refresh_proxies();
            }
        }

        match action {
            PopoverAction::None => {}
            PopoverAction::Refresh => {
                self.spawn_refresh_proxies();
                self.reload_traffic_data();
                if self.popover_state.tab == PopoverTab::Token && self.settings.ai.enabled {
                    if let Some(ref w) = self.ai_worker {
                        w.send(AiCommand::ScanNow {
                            force_unpause: false,
                        });
                    }
                }
            }
            PopoverAction::OpenMainWindow => {
                let target_tab = if self.popover_state.tab == PopoverTab::Token {
                    NavTab::AiUsage
                } else {
                    self.tab
                };
                self.open_main_from_popover(ui, target_tab);
            }
            PopoverAction::OpenSettings => {
                self.open_main_from_popover(ui, NavTab::Settings);
            }
            PopoverAction::OpenAiSettings => {
                self.open_main_from_popover(ui, NavTab::Settings);
                self.settings_state.section = SettingsSection::Ai;
            }
            PopoverAction::OpenConnections => {
                self.open_main_from_popover(ui, NavTab::Connections);
            }
            PopoverAction::SetMode(m) => self.set_mode(m),
            PopoverAction::SelectNode { group, node } => self.select_proxy_node(group, node),
            PopoverAction::SelectAiRange(r) => {
                self.ai_state.range = r;
                self.ai_state.selected_day = None;
                if let Some(ref w) = self.ai_worker {
                    w.send(AiCommand::SetRange(r));
                }
            }
            PopoverAction::SelectAiDay(day) => {
                self.ai_state.selected_day = day;
                if let Some(ref w) = self.ai_worker {
                    w.send(AiCommand::SetSelectedDay(day));
                }
            }
            PopoverAction::ToggleSystemProxy(on) => self.toggle_system_proxy(on),
            PopoverAction::ToggleTun(on) => self.toggle_tun(on),
            PopoverAction::ToggleTraySpeed(on) => {
                self.settings.show_tray_speed = on;
                let _ = self.settings.save(&self.data_dir);
                if let Some(ref c) = self.collector {
                    c.send(CollectorCommand::SetShowTraySpeed(on));
                }
                self.refresh_tray();
            }
            PopoverAction::TestGroupDelay(group_name) => self.spawn_test_group(&group_name),
            PopoverAction::Quit => {
                self.pending_quit = true;
                self.waker.wake();
            }
        }
    }

    fn render_main_ui(&mut self, ui: &mut Ui<'_>) {
        let win_size = ui.window_size();
        if !self.main_configured {
            if let Ok(handle) = ui.window_handle() {
                let is_glass = self.settings.panel_style == PanelStyle::LiquidGlass;
                platform::configure_main_window(
                    handle.as_raw(),
                    self.settings.theme_mode,
                    is_glass,
                    self.settings.active_opacity_alpha(),
                );
                self.titlebar_metrics = platform::titlebar_metrics(handle.as_raw());
                self.last_win_size = win_size;
                self.main_configured = true;
            }
            ui.set_zoom(self.settings.ui_scale_pct as f32 / 100.0);
        } else if self.titlebar_metrics.is_none() || self.last_win_size != win_size {
            if let Ok(handle) = ui.window_handle() {
                self.titlebar_metrics = platform::titlebar_metrics(handle.as_raw());
                self.last_win_size = win_size;
            }
        }

        let prev_tab = self.tab;

        let composing = !ui.input().preedit.is_empty();
        if !composing && ui.shortcut_pressed(Shortcut::command('w')) {
            self.pending_close_main = true;
            self.waker.wake();
            return;
        }
        if !composing && !self.onboarding_active {
            if ui.shortcut_pressed(Shortcut::command('1')) {
                self.tab = NavTab::Traffic;
            } else if ui.shortcut_pressed(Shortcut::command('2')) {
                self.tab = NavTab::Connections;
            } else if ui.shortcut_pressed(Shortcut::command('3')) {
                self.tab = NavTab::Proxies;
            } else if ui.shortcut_pressed(Shortcut::command('4')) {
                self.tab = NavTab::Profiles;
            } else if ui.shortcut_pressed(Shortcut::command('5')) {
                self.tab = NavTab::Settings;
                self.settings_menu_open = true;
            } else if ui.shortcut_pressed(Shortcut::command('6')) {
                self.tab = NavTab::AiUsage;
            } else if ui.shortcut_pressed(Shortcut::command('\\')) {
                self.sidebar_collapsed = !self.sidebar_collapsed;
            } else if ui.shortcut_pressed(Shortcut::command('r')) {
                self.spawn_refresh_proxies();
                self.reload_traffic_data();
                if self.tab == NavTab::AiUsage {
                    if let Some(ref w) = self.ai_worker {
                        w.send(AiCommand::ScanNow { force_unpause: false });
                    }
                }
            }
        }

        if let Some((msg, tone)) = self.pending_toast.take() {
            let t = ui.toast(msg);
            let _ = match tone {
                Tone::Danger => t.danger(),
                Tone::Success => t.success(),
                Tone::Warning => t.warning(),
                _ => t,
            };
        }

        let p = palette_for_style(
            ui.theme().is_dark(),
            self.settings.accent_preset,
            self.settings.panel_style,
        );
        let cpui_insets = ui.title_bar_insets();
        // Exact vertical alignment: `height == center_y * 2.0` so the horizontal line joining
        // macOS's 3 traffic light circle centers EXACTLY bisects both the sidebar header and
        // the right header bar vertically.
        let (traffic_left, top_h) = match self.titlebar_metrics {
            Some((left, _cy, h)) => (left, h.max(HEADER_HEIGHT)),
            None => (cpui_insets.left, cpui_insets.height.max(HEADER_HEIGHT)),
        };

        if self.onboarding_active {
            let tun_installed = self.cached_tun_installed;
            let existing_count = self.profiles.entries().len();
            let action = render_onboarding_view(
                ui,
                &mut self.onboarding_state,
                &mut self.settings,
                &self.kernel_state,
                &mut self.sys_proxy,
                tun_installed,
                existing_count,
                traffic_left,
                top_h,
                p,
            );
            match action {
                OnboardingAction::None => {}
                OnboardingAction::PickCustomClashDir(dir) => {
                    let info = inspect_clash_dir(&dir, ClashClientKind::Custom);
                    self.onboarding_state.detected_sources.push(info);
                    self.onboarding_state.selected_source_idx =
                        self.onboarding_state.detected_sources.len().saturating_sub(1);
                    self.onboarding_state.error = None;
                }
                OnboardingAction::ImportClash { dir, kind } => {
                    self.onboarding_state.busy = true;
                    self.onboarding_state.busy_label = "正在无损迁移配置并校验...".to_string();
                    self.onboarding_state.error = None;
                    self.onboarding_state.import_report = None;
                    let data_dir = self.data_dir.clone();
                    let settings = self.settings.clone();
                    let tx = self.bg_tx.clone();
                    let waker = self.waker.clone();
                    spawn_bg("cicada-import", move || {
                        let mut store = ProfileStore::load(&data_dir);
                        let res =
                            import_from_clash_source(&dir, kind, &data_dir, &mut store, &settings);
                        let _ = tx.send(BgMessage::ClashImported(res));
                        waker.wake();
                    });
                }
                OnboardingAction::ImportSubscription { url } => {
                    self.onboarding_state.busy = true;
                    self.onboarding_state.busy_label = "正在拉取订阅...".to_string();
                    self.onboarding_state.error = None;
                    let data_dir = self.data_dir.clone();
                    let tx = self.bg_tx.clone();
                    let waker = self.waker.clone();
                    spawn_bg("cicada-sub", move || {
                        let res = fetch_and_write_subscription(&data_dir, "", &url);
                        let _ = tx.send(BgMessage::ProfileAdded(res));
                        waker.wake();
                    });
                }
                OnboardingAction::ImportLocalYaml(path) => {
                    self.onboarding_state.busy = true;
                    self.onboarding_state.busy_label = "正在导入并校验 YAML...".to_string();
                    self.onboarding_state.error = None;
                    let data_dir = self.data_dir.clone();
                    let settings = self.settings.clone();
                    let tx = self.bg_tx.clone();
                    let waker = self.waker.clone();
                    spawn_bg("cicada-local-yml", move || {
                        let mut store = ProfileStore::load(&data_dir);
                        let res = import_local_yaml_file(&path, &mut store).and_then(|entry| {
                            let rt = store.build_runtime_config(&entry.id, &settings)?;
                            validate_runtime_config(&data_dir, &rt)?;
                            Ok(entry)
                        });
                        let _ = tx.send(BgMessage::LocalProfileImported(res));
                        waker.wake();
                    });
                }
                OnboardingAction::ReconnectKernel => {
                    self.spawn_connect_or_start_kernel(true, false);
                }
                OnboardingAction::ToggleSystemProxy(on) => self.toggle_system_proxy(on),
                OnboardingAction::InstallTunService => self.install_tun_service(),
                OnboardingAction::TogglePanelStyle => {
                    self.opacity_save_due = None;
                    let _ = self.settings.save(&self.data_dir);
                    self.pending_reopen_main = Some(self.tab);
                    self.waker.wake();
                }
                OnboardingAction::OpacityChanged => {
                    self.opacity_save_due =
                        Some(Instant::now() + Duration::from_millis(OPACITY_SAVE_DEBOUNCE_MS));
                    if let Ok(handle) = ui.window_handle() {
                        platform::set_window_opacity(
                            handle.as_raw(),
                            self.settings.active_opacity_alpha(),
                        );
                    }
                }
                OnboardingAction::SaveAppearance => self.apply_settings_update(ui),
                OnboardingAction::Finish | OnboardingAction::Skip => {
                    self.opacity_save_due = None;
                    self.settings.onboarding_completed = true;
                    let _ = self.settings.save(&self.data_dir);
                    self.onboarding_active = false;
                    self.onboarding_state.step = OnboardingStep::Source;
                    self.onboarding_state.release_assets();
                    if !self.kernel_state.is_connected() {
                        self.spawn_connect_or_start_kernel(false, false);
                    }
                }
            }
            return;
        }

        let rates = self.current_live_rates();
        let conn_count = self.current_conn_count();

        ui.row().style(Style::row().fill().bg(p.s2)).children(|ui| {
            let side_w = if self.sidebar_collapsed {
                SIDEBAR_COLLAPSED_WIDTH
            } else {
                SIDEBAR_WIDTH
            };

            ui.column()
                .style(Style::column().w(side_w).h_fill().bg(p.s1))
                .children(|ui| {
                    // Integrated titlebar row bisected by traffic light center line.
                    // When collapsed, `side_w` is narrower than macOS traffic lights, so the
                    // expand button moves into the main header bar clear of the green button.
                    ui.row()
                        .style(
                            Style::row()
                                .w_fill()
                                .h(top_h)
                                .pl(if self.sidebar_collapsed {
                                    0.0
                                } else {
                                    (traffic_left + 2.0).max(12.0)
                                })
                                .pr(12.0)
                                .items_center()
                                .gap(6.0),
                        )
                        .drag_window()
                        .children(|ui| {
                            if !self.sidebar_collapsed {
                                if ui
                                    .button("")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Sidebar)
                                    .tooltip(format!("收起侧栏 ({MOD_KEY}\\)"))
                                    .clicked()
                                {
                                    self.sidebar_collapsed = true;
                                }
                                cicada_mark(ui, 15.0, p.t1);
                                ui.text(APP_NAME).text_sm().font_semibold().text_color(p.t1);
                                ui.spacer();
                            }
                        });

                    if !self.sidebar_collapsed {
                        // Ultra-clean simplified navigation (zero section-header noise)
                        ui.column()
                            .style(Style::column().fill().px(10.0).pt(10.0).pb(6.0).gap(2.0))
                            .children(|ui| {
                                ui.sidebar_item(&mut self.tab, NavTab::Proxies, "代理")
                                    .icon(IconName::Globe);
                                ui.sidebar_item(&mut self.tab, NavTab::Traffic, "流量")
                                    .icon(IconName::History);
                                ui.sidebar_item(&mut self.tab, NavTab::AiUsage, "AI")
                                    .icon(IconName::Sparkle);
                                if conn_count > 0 {
                                    ui.sidebar_item(&mut self.tab, NavTab::Connections, "连接")
                                        .icon(IconName::ArrowLeftRight)
                                        .badge(format!("{conn_count}"));
                                } else {
                                    ui.sidebar_item(&mut self.tab, NavTab::Connections, "连接")
                                        .icon(IconName::ArrowLeftRight);
                                }
                                ui.sidebar_item(&mut self.tab, NavTab::Profiles, "配置")
                                    .icon(IconName::FileConfig);

                                ui.spacer();

                                ui.collapsible("设置")
                                    .open(&mut self.settings_menu_open)
                                    .children(|ui| {
                                        let mut sub = if self.tab == NavTab::Settings {
                                            match self.settings_state.section {
                                                SettingsSection::Appearance => {
                                                    SettingsSubNav::Appearance
                                                }
                                                SettingsSection::Ai => SettingsSubNav::Ai,
                                                SettingsSection::General => SettingsSubNav::General,
                                            }
                                        } else {
                                            SettingsSubNav::None
                                        };
                                        let before = sub;
                                        ui.sidebar_item(&mut sub, SettingsSubNav::Appearance, "外观")
                                            .icon(IconName::Palette);
                                        ui.sidebar_item(&mut sub, SettingsSubNav::Ai, "AI 统计")
                                            .icon(IconName::Sparkle);
                                        ui.sidebar_item(&mut sub, SettingsSubNav::General, "通用")
                                            .icon(IconName::Settings);
                                        if sub != before {
                                            match sub {
                                                SettingsSubNav::Appearance => {
                                                    self.tab = NavTab::Settings;
                                                    self.settings_state.section =
                                                        SettingsSection::Appearance;
                                                }
                                                SettingsSubNav::Ai => {
                                                    self.tab = NavTab::Settings;
                                                    self.settings_state.section =
                                                        SettingsSection::Ai;
                                                }
                                                SettingsSubNav::General => {
                                                    self.tab = NavTab::Settings;
                                                    self.settings_state.section =
                                                        SettingsSection::General;
                                                }
                                                SettingsSubNav::None => {}
                                            }
                                        }
                                    });
                            });

                        hairline_divider(ui, p);

                        ui.row()
                            .style(
                                Style::row()
                                    .w_fill()
                                    .h(34.0)
                                    .px(14.0)
                                    .items_center()
                                    .gap(8.0),
                            )
                            .children(|ui| {
                                status_dot(
                                    ui,
                                    6.0,
                                    if self.kernel_state.is_connected() {
                                        p.ok
                                    } else {
                                        p.danger
                                    },
                                );
                                ui.text(self.kernel_state.short_label())
                                    .text_sm()
                                    .text_color(p.t2)
                                    .truncate();
                            });
                    } else {
                        ui.column()
                            .style(Style::column().fill().py(8.0).gap(4.0).items_center())
                            .children(|ui| {
                                compact_nav_btn(
                                    ui,
                                    p,
                                    &mut self.tab,
                                    NavTab::Proxies,
                                    IconName::Globe,
                                    &format!("代理 ({MOD_KEY}3)"),
                                );
                                compact_nav_btn(
                                    ui,
                                    p,
                                    &mut self.tab,
                                    NavTab::Traffic,
                                    IconName::History,
                                    &format!("流量 ({MOD_KEY}1)"),
                                );
                                compact_nav_btn(
                                    ui,
                                    p,
                                    &mut self.tab,
                                    NavTab::AiUsage,
                                    IconName::Sparkle,
                                    &format!("AI ({MOD_KEY}6)"),
                                );
                                compact_nav_btn(
                                    ui,
                                    p,
                                    &mut self.tab,
                                    NavTab::Connections,
                                    IconName::ArrowLeftRight,
                                    &format!("连接 ({MOD_KEY}2)"),
                                );
                                compact_nav_btn(
                                    ui,
                                    p,
                                    &mut self.tab,
                                    NavTab::Profiles,
                                    IconName::FileConfig,
                                    &format!("配置 ({MOD_KEY}4)"),
                                );
                                ui.spacer();
                                compact_nav_btn(
                                    ui,
                                    p,
                                    &mut self.tab,
                                    NavTab::Settings,
                                    IconName::Settings,
                                    &format!("设置 ({MOD_KEY}5)"),
                                );
                                ui.row()
                                    .style(Style::row().py(8.0).justify_center())
                                    .children(|ui| {
                                        status_dot(
                                            ui,
                                            6.0,
                                            if self.kernel_state.is_connected() {
                                                p.ok
                                            } else {
                                                p.danger
                                            },
                                        );
                                    });
                            });
                    }
                });

            // Main content area: header row aligned to EXACT same `top_h` centerline
            let header_left_pad = if self.sidebar_collapsed {
                (traffic_left - side_w + 4.0).max(18.0)
            } else {
                18.0
            };
            ui.column().style(Style::column().fill()).children(|ui| {
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .h(top_h)
                            .pl(header_left_pad)
                            .pr(18.0)
                            .items_center()
                            .justify_between()
                            .gap(12.0),
                    )
                    .drag_window()
                    .children(|ui| {
                        ui.row()
                            .style(Style::row().items_center().gap(6.0))
                            .children(|ui| {
                                if self.sidebar_collapsed
                                    && ui
                                        .button("")
                                        .ghost()
                                        .small()
                                        .icon(IconName::SidebarCollapsed)
                                        .tooltip(format!("展开侧栏 ({MOD_KEY}\\)"))
                                        .clicked()
                                {
                                    self.sidebar_collapsed = false;
                                }
                                ui.text(self.page_title())
                                    .text_sm()
                                    .font_medium()
                                    .text_color(p.t2);
                            });

                        ui.row()
                            .style(Style::row().items_center().gap(10.0))
                            .children(|ui| {
                                if self.kernel_state.is_connected()
                                    && (rates.up_bps > 0 || rates.down_bps > 0)
                                {
                                    ui.text(format!(
                                        "↑{}  ↓{}",
                                        format_rate(rates.up_bps),
                                        format_rate(rates.down_bps)
                                    ))
                                    .text_sm()
                                    .text_color(p.t3);
                                }

                                if let Some(ref rel) = self.update_state.available {
                                    let skipped = self.settings.skipped_update_version.as_deref()
                                        == Some(rel.version.as_str());
                                    if !skipped
                                        || self.update_state.downloading
                                        || self.update_state.installing
                                    {
                                        let (label, icon) = if self.update_state.installing {
                                            ("安装中".to_string(), IconName::Download)
                                        } else if self.update_state.downloading {
                                            let pct = if self.update_state.total_bytes > 0 {
                                                ((self.update_state.downloaded_bytes * 100)
                                                    / self.update_state.total_bytes)
                                                    .min(100)
                                            } else {
                                                0
                                            };
                                            (format!("{pct}%"), IconName::Download)
                                        } else {
                                            (format!("v{}", rel.version), IconName::ArrowUp)
                                        };
                                        if ui
                                            .button(label)
                                            .small()
                                            .icon(icon)
                                            .tooltip(format!("发现新版本 v{}", rel.version))
                                            .clicked()
                                        {
                                            ui.open_dialog(UPDATE_DIALOG_KEY);
                                        }
                                    }
                                }

                                if ui
                                    .button("")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Refresh)
                                    .tooltip(format!("刷新 ({MOD_KEY}R)"))
                                    .clicked()
                                {
                                    self.spawn_refresh_proxies();
                                    self.reload_traffic_data();
                                }

                                #[cfg(not(target_os = "macos"))]
                                {
                                    if ui
                                        .button("最小化")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Minus)
                                        .icon_only()
                                        .tooltip("最小化")
                                        .clicked()
                                    {
                                        ui.minimize_window();
                                    }
                                    let maximized = ui.window_maximized();
                                    let max_icon = if maximized {
                                        IconName::WindowRestore
                                    } else {
                                        IconName::WindowMaximize
                                    };
                                    if ui
                                        .button(if maximized { "还原" } else { "最大化" })
                                        .ghost()
                                        .small()
                                        .icon(max_icon)
                                        .icon_only()
                                        .maximize_button()
                                        .tooltip(if maximized { "还原" } else { "最大化" })
                                        .clicked()
                                    {
                                        ui.set_window_maximized(!maximized);
                                    }
                                    if ui
                                        .button("关闭")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Close)
                                        .icon_only()
                                        .tooltip("关闭窗口")
                                        .clicked()
                                    {
                                        ui.close_window();
                                    }
                                }
                            });
                    });

                match self.tab {
                    NavTab::Traffic => {
                        match render_traffic_view(
                            ui,
                            &mut self.traffic_state,
                            &self.timeline,
                            &self.ranking,
                            self.detail.as_ref(),
                            &self.icons,
                            p,
                        ) {
                            TrafficAction::None => {}
                            TrafficAction::Reload => self.reload_traffic_data(),
                            TrafficAction::SelectApp(_) => self.reload_app_detail(),
                            TrafficAction::CopyRule(rule) => {
                                let _ = platform::copy_text_to_clipboard(&rule);
                                self.show_toast_tone(format!("已复制: {rule}"), Tone::Success);
                            }
                        }
                    }
                    NavTab::AiUsage => {
                        let scanning = self
                            .ai_shared
                            .as_ref()
                            .is_some_and(|s| s.is_scanning());
                        match render_ai_view(
                            ui,
                            &mut self.ai_state,
                            self.settings.ai.enabled,
                            self.settings.ai.paused_after_clear,
                            scanning,
                            &self.ai_local_ledger,
                            &self.ai_domain_ledger,
                            &self.ai_domain_traffic,
                            self.ai_reconcile.as_ref(),
                            self.ai_last_error.as_deref(),
                            p,
                        ) {
                            AiAction::None => {}
                            AiAction::ChangeRange(r) => {
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::SetRange(r));
                                }
                            }
                            AiAction::SelectDay(day) => {
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::SetSelectedDay(day));
                                }
                            }
                            AiAction::ScanNow { force_unpause } => {
                                if force_unpause {
                                    self.settings.ai.paused_after_clear = false;
                                    let _ = self.settings.save(&self.data_dir);
                                }
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::ScanNow { force_unpause });
                                }
                            }
                            AiAction::OpenAiSettings => {
                                self.tab = NavTab::Settings;
                                self.settings_menu_open = true;
                                self.settings_state.section = SettingsSection::Ai;
                            }
                            AiAction::RecordDecision {
                                local,
                                domain,
                                verdict,
                            } => {
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::RecordReconcileDecision {
                                        local,
                                        domain,
                                        verdict,
                                    });
                                }
                            }
                        }
                    }
                    NavTab::Connections => {
                        let (active_conns, conns_rev) = self
                            .collector_shared
                            .as_ref()
                            .map(|s| s.connections_snapshot())
                            .unwrap_or_else(|| (Arc::from([]), 0));
                        match render_connections_view(
                            ui,
                            &mut self.connections_state,
                            &active_conns,
                            conns_rev,
                            p,
                        ) {
                            ConnectionsAction::None => {}
                            ConnectionsAction::CloseOne(id) => {
                                if let Some(ep) = self.endpoint.clone() {
                                    spawn_bg("cicada-close-c", move || {
                                        let _ = MihomoApi::new(ep).close_connection(&id);
                                    });
                                }
                            }
                            ConnectionsAction::CloseAll => {
                                if let Some(ep) = self.endpoint.clone() {
                                    spawn_bg("cicada-close-all", move || {
                                        let _ = MihomoApi::new(ep).close_all_connections();
                                    });
                                }
                            }
                            ConnectionsAction::CopyText(text) => {
                                let _ = platform::copy_text_to_clipboard(&text);
                                self.show_toast_tone(format!("已复制: {text}"), Tone::Success);
                            }
                        }
                    }
                    NavTab::Proxies => {
                        match render_proxy_view(
                            ui,
                            &mut self.proxy_state,
                            &self.proxies,
                            &mut self.mode,
                            &mut self.sys_proxy,
                            &mut self.tun_enabled,
                            p,
                        ) {
                            ProxyAction::None => {}
                            ProxyAction::SetMode(m) => self.set_mode(m),
                            ProxyAction::ToggleSystemProxy(on) => self.toggle_system_proxy(on),
                            ProxyAction::ToggleTun(on) => self.toggle_tun(on),
                            ProxyAction::SelectNode { group, node } => {
                                self.select_proxy_node(group, node);
                            }
                            ProxyAction::TestGroupDelay(group_name) => {
                                self.spawn_test_group(&group_name);
                            }
                            ProxyAction::TestNodeDelay(name) => {
                                self.spawn_test_node(name);
                            }
                            ProxyAction::CopyNodeName(name) => {
                                let _ = platform::copy_text_to_clipboard(&name);
                                self.show_toast_tone(format!("已复制: {name}"), Tone::Success);
                            }
                        }
                    }
                    NavTab::Profiles => {
                        let has_verge = self.cached_has_verge;
                        match render_profiles_view(
                            ui,
                            &mut self.profiles_state,
                            self.profiles.entries(),
                            self.settings.active_profile_id.as_deref(),
                            has_verge,
                            p,
                        ) {
                            ProfilesAction::None => {}
                            ProfilesAction::AddRemote { name, url } => {
                                let data_dir = self.data_dir.clone();
                                let tx = self.bg_tx.clone();
                                let waker = self.waker.clone();
                                self.show_toast("正在导入订阅...");
                                spawn_bg("cicada-add-sub", move || {
                                    let res = fetch_and_write_subscription(&data_dir, &name, &url);
                                    let _ = tx.send(BgMessage::ProfileAdded(res));
                                    waker.wake();
                                });
                            }
                            ProfilesAction::ImportVerge => {
                                if let Some(dir) = default_clash_verge_dir() {
                                    let data_dir = self.data_dir.clone();
                                    let settings = self.settings.clone();
                                    let tx = self.bg_tx.clone();
                                    let waker = self.waker.clone();
                                    self.show_toast("正在迁移 Clash Verge 配置...");
                                    spawn_bg("cicada-verge", move || {
                                        let mut store = ProfileStore::load(&data_dir);
                                        let res = import_from_clash_source(
                                            &dir,
                                            ClashClientKind::ClashVergeRev,
                                            &data_dir,
                                            &mut store,
                                            &settings,
                                        );
                                        let _ = tx.send(BgMessage::ClashImported(res));
                                        waker.wake();
                                    });
                                }
                            }
                            ProfilesAction::Activate(_)
                                if self.proxy_job.is_some() || self.kernel_connecting =>
                            {
                                self.show_toast("代理切换中，请稍后重试");
                            }
                            ProfilesAction::Activate(id) => {
                                self.settings.active_profile_id = Some(id.clone());
                                let _ = self.settings.save(&self.data_dir);
                                if self.kernel_state.is_external() {
                                    self.show_toast("已设为默认配置（外连模式不覆盖外部内核）");
                                } else {
                                    let profiles = self.profiles.clone();
                                    let settings = self.settings.clone();
                                    let ep = self.endpoint.clone();
                                    let tx = self.bg_tx.clone();
                                    let waker = self.waker.clone();
                                    self.show_toast("正在切换配置...");
                                    self.proxy_job = Some(thread::spawn(move || {
                                        let (result, need_connect_kernel) =
                                            match profiles.build_runtime_config(&id, &settings) {
                                                Ok(path) => {
                                                    if let Some(ep) = ep {
                                                        let path_str =
                                                            path.to_string_lossy().to_string();
                                                        (
                                                            MihomoApi::new(ep)
                                                                .reload_config_path(&path_str),
                                                            false,
                                                        )
                                                    } else {
                                                        (Ok(()), true)
                                                    }
                                                }
                                                Err(err) => (Err(err), false),
                                            };
                                        let _ = tx.send(BgMessage::ProfileActivated {
                                            result,
                                            need_connect_kernel,
                                        });
                                        waker.wake();
                                    }));
                                }
                            }
                            ProfilesAction::Refresh(id) => {
                                if let Some(entry) = self.profiles.profile_entry(&id) {
                                    let data_dir = self.data_dir.clone();
                                    let tx = self.bg_tx.clone();
                                    let waker = self.waker.clone();
                                    self.show_toast("正在更新订阅...");
                                    spawn_bg("cicada-ref-sub", move || {
                                        let res = refresh_and_write_profile(&data_dir, entry);
                                        let _ = tx.send(BgMessage::ProfileRefreshed(res));
                                        waker.wake();
                                    });
                                }
                            }
                            ProfilesAction::Delete(id) => {
                                let _ = self.profiles.delete_profile(&id);
                                if self.settings.active_profile_id.as_deref() == Some(id.as_str()) {
                                    self.settings.active_profile_id =
                                        self.profiles.entries().first().map(|e| e.id.clone());
                                    let _ = self.settings.save(&self.data_dir);
                                }
                            }
                            ProfilesAction::OpenProfileFile(id) => {
                                if let Some(path) = self.profiles.profile_file_path(&id) {
                                    let _ = platform::open_path(&path);
                                }
                            }
                            ProfilesAction::OpenOverrideFile => {
                                if let Ok(path) = self.profiles.ensure_override_file() {
                                    let _ = platform::open_path(&path);
                                }
                            }
                        }
                    }
                    NavTab::Settings => {
                        let tun_installed = self.cached_tun_installed;
                        let update_checking = self.update_state.checking;
                        let available_ver = self
                            .update_state
                            .available
                            .as_ref()
                            .map(|r| r.version.clone());
                        match render_settings_view(
                            ui,
                            &mut self.settings_state,
                            &mut self.settings,
                            &self.ai_secrets,
                            &self.ai_pricing_meta,
                            &self.ai_source_states,
                            &self.custom_fonts,
                            &self.kernel_state,
                            tun_installed,
                            update_checking,
                            available_ver.as_deref(),
                            p,
                        ) {
                            SettingsAction::None => {}
                            SettingsAction::SaveSettings => self.apply_settings_update(ui),
                            SettingsAction::OpacityChanged => {
                                self.opacity_save_due = Some(
                                    Instant::now()
                                        + Duration::from_millis(OPACITY_SAVE_DEBOUNCE_MS),
                                );
                                if let Ok(handle) = ui.window_handle() {
                                    platform::set_window_opacity(
                                        handle.as_raw(),
                                        self.settings.active_opacity_alpha(),
                                    );
                                }
                            }
                            SettingsAction::ToggleFindProcessMode => self.apply_find_process_mode(),
                            SettingsAction::TogglePanelStyle => {
                                self.opacity_save_due = None;
                                let _ = self.settings.save(&self.data_dir);
                                self.pending_reopen_main = Some(NavTab::Settings);
                                self.waker.wake();
                            }
                            SettingsAction::ImportUiFont(path) => {
                                match import_custom_font(&self.data_dir, &path) {
                                    Ok(entry) => {
                                        self.settings.ui_font = Some(entry.file_name);
                                        let _ = self.settings.save(&self.data_dir);
                                        self.custom_fonts = list_custom_fonts(&self.data_dir);
                                        self.pending_relaunch_appearance = true;
                                        self.waker.wake();
                                    }
                                    Err(err) => self.show_toast_tone(err, Tone::Danger),
                                }
                            }
                            SettingsAction::ImportMonoFont(path) => {
                                match import_custom_font(&self.data_dir, &path) {
                                    Ok(entry) => {
                                        self.settings.mono_font = Some(entry.file_name);
                                        let _ = self.settings.save(&self.data_dir);
                                        self.custom_fonts = list_custom_fonts(&self.data_dir);
                                        self.pending_relaunch_appearance = true;
                                        self.waker.wake();
                                    }
                                    Err(err) => self.show_toast_tone(err, Tone::Danger),
                                }
                            }
                            SettingsAction::DeleteCustomFont(file_name) => {
                                match delete_custom_font(&self.data_dir, &file_name) {
                                    Ok(()) => {
                                        let mut changed = false;
                                        if self.settings.ui_font.as_deref()
                                            == Some(file_name.as_str())
                                        {
                                            self.settings.ui_font = None;
                                            changed = true;
                                        }
                                        if self.settings.mono_font.as_deref()
                                            == Some(file_name.as_str())
                                        {
                                            self.settings.mono_font = None;
                                            changed = true;
                                        }
                                        self.custom_fonts = list_custom_fonts(&self.data_dir);
                                        if changed {
                                            let _ = self.settings.save(&self.data_dir);
                                            self.pending_relaunch_appearance = true;
                                            self.waker.wake();
                                        } else {
                                            self.show_toast_tone("已删除字体", Tone::Success);
                                        }
                                    }
                                    Err(err) => self.show_toast_tone(err, Tone::Danger),
                                }
                            }
                            SettingsAction::FontSelectionChanged => {
                                let _ = self.settings.save(&self.data_dir);
                                self.pending_relaunch_appearance = true;
                                self.waker.wake();
                            }
                            SettingsAction::ReconnectKernel => {
                                self.spawn_connect_or_start_kernel(true, false);
                            }
                            SettingsAction::InstallTunService => self.install_tun_service(),
                            SettingsAction::UninstallTunService
                                if self.proxy_job.is_some() || self.kernel_connecting =>
                            {
                                self.show_toast("代理切换中，请稍后重试");
                            }
                            SettingsAction::UninstallTunService => {
                                let tx = self.bg_tx.clone();
                                let waker = self.waker.clone();
                                self.proxy_job = Some(thread::spawn(move || {
                                    let result = platform::uninstall_tun_service();
                                    let _ = tx.send(BgMessage::TunUninstalled { result });
                                    waker.wake();
                                }));
                            }
                            SettingsAction::ClearHistory => {
                                if let Some(ref c) = self.collector {
                                    c.send(CollectorCommand::ClearHistory);
                                } else if let Some(db) = self.ensure_db() {
                                    let _ = db.clear_traffic_history();
                                }
                                self.timeline = TimelineData::default();
                                self.ranking.clear();
                                self.detail = None;
                                self.icons.clear();
                                self.icons_requested.clear();
                                self.show_toast_tone("统计数据已清空", Tone::Success);
                            }
                            SettingsAction::ClearAiData => {
                                self.settings.ai.paused_after_clear = true;
                                let _ = self.settings.save(&self.data_dir);
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::ClearAllAiData);
                                }
                                self.ai_local_ledger = AiLedgerSnapshot::default();
                                self.ai_domain_ledger = AiLedgerSnapshot::default();
                                self.ai_reconcile = None;
                                self.ai_source_states.clear();
                                self.show_toast_tone("AI 统计数据已清空并暂停自动导入", Tone::Success);
                            }
                            SettingsAction::RefreshAiPricing => {
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::RefreshPricing { force: true });
                                }
                                self.show_toast_tone("正在刷新价格表", Tone::Success);
                            }
                            SettingsAction::OpenCustomPricingFile => {
                                let dir = self.data_dir.join("ai_engine");
                                let _ = ensure_private_dir(&dir);
                                let path = dir.join("custom-pricing.json");
                                if !path.exists() {
                                    let _ = std::fs::write(&path, "{\n  \"models\": {}\n}\n");
                                }
                                let _ = platform::open_path(&path);
                            }
                            SettingsAction::SaveAiDomain { cfg, new_token } => {
                                if let Some(tok) = new_token {
                                    self.ai_secrets.set(cfg.id.clone(), tok);
                                    let _ = self.ai_secrets.save(&self.data_dir);
                                }
                                if let Some(slot) = self
                                    .settings
                                    .ai
                                    .custom_domains
                                    .iter_mut()
                                    .find(|d| d.id == cfg.id)
                                {
                                    *slot = cfg;
                                } else {
                                    self.settings.ai.custom_domains.push(cfg);
                                }
                                let _ = self.settings.save(&self.data_dir);
                                self.start_or_update_ai_worker();
                                self.show_toast_tone("监控域名已保存", Tone::Success);
                            }
                            SettingsAction::DeleteAiDomain(id) => {
                                self.settings.ai.custom_domains.retain(|d| d.id != id);
                                self.ai_secrets.remove(&id);
                                let _ = self.ai_secrets.save(&self.data_dir);
                                let _ = self.settings.save(&self.data_dir);
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::ClearDomainData(id));
                                }
                                self.start_or_update_ai_worker();
                                self.show_toast_tone("已删除监控域名", Tone::Success);
                            }
                            SettingsAction::TestAiDomain { cfg, token_override } => {
                                self.settings_state.domain_form.test_message =
                                    Some((true, "测试中...".to_string()));
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::TestCustomDomain {
                                        cfg,
                                        token_override,
                                    });
                                }
                            }
                            SettingsAction::SyncAiDomain(id) => {
                                if let Some(ref w) = self.ai_worker {
                                    w.send(AiCommand::SyncDomain { domain_id: id });
                                }
                                self.show_toast_tone("正在同步站点日志", Tone::Success);
                            }
                            SettingsAction::OpenDataDir => {
                                let _ = platform::open_path(&self.data_dir);
                            }
                            SettingsAction::OpenOnboarding => {
                                self.cached_tun_installed = platform::tun_service_installed();
                                self.onboarding_state = OnboardingState::with_detected(
                                    detect_clash_sources(),
                                    self.kernel_state.is_external(),
                                );
                                self.onboarding_active = true;
                            }
                            SettingsAction::CheckForUpdates => {
                                self.spawn_update_check(true);
                            }
                            SettingsAction::OpenUpdateDialog => {
                                ui.open_dialog(UPDATE_DIALOG_KEY);
                            }
                        }
                    }
                }
            });
        });

        self.render_update_dialog(ui, p);

        if self.tab != prev_tab {
            self.sync_collector_ui_mode();
            match self.tab {
                NavTab::Traffic => self.reload_traffic_data(),
                NavTab::AiUsage => {
                    if let Some(ref w) = self.ai_worker {
                        w.send(AiCommand::RefreshSnapshot);
                    }
                }
                NavTab::Proxies => self.spawn_refresh_proxies(),
                NavTab::Profiles => {
                    self.cached_has_verge = default_clash_verge_dir().is_some();
                }
                NavTab::Settings => {
                    self.cached_tun_installed = platform::tun_service_installed();
                }
                NavTab::Connections => {}
            }
        }
    }

    fn render_update_dialog(&mut self, ui: &mut Ui<'_>, p: crate::ui::theme::Palette) {
        if self.pending_open_update_dialog {
            self.pending_open_update_dialog = false;
            if self.update_state.available.is_some() {
                ui.open_dialog(UPDATE_DIALOG_KEY);
            }
        }

        let Some(release) = self.update_state.available.clone() else {
            return;
        };

        let busy = self.update_state.downloading || self.update_state.installing;
        let downloaded = self.update_state.downloaded_bytes;
        let total = self.update_state.total_bytes;
        let err_text = self.update_state.error.clone();

        let mut start_install = false;
        let mut open_release_page = false;
        let mut skip_version = false;

        ui.dialog(UPDATE_DIALOG_KEY)
            .title(format!("发现新版本 v{}", release.version))
            .children(|ui| {
                ui.column()
                    .style(Style::column().w(380.0).gap(12.0))
                    .children(|ui| {
                        ui.row()
                            .style(Style::row().w_fill().items_center().justify_between().gap(8.0))
                            .children(|ui| {
                                ui.text(format!("v{CURRENT_VERSION} → v{}", release.version))
                                    .text_sm()
                                    .font_medium()
                                    .text_color(p.t1);
                                if let Some(ref asset) = release.asset {
                                    if asset.size > 0 {
                                        ui.text(format_bytes(asset.size))
                                            .text_sm()
                                            .text_color(p.t3);
                                    }
                                }
                            });

                        if !release.notes.is_empty() {
                            ui.column()
                                .style(
                                    Style::column()
                                        .w_fill()
                                        .h(160.0)
                                        .rounded(8.0)
                                        .bg(p.s1),
                                )
                                .children(|ui| {
                                    ui.scroll()
                                        .fill()
                                        .scrollbar(Scrollbar::Hover)
                                        .children(|ui| {
                                            ui.column()
                                                .style(Style::column().w_fill().p(10.0))
                                                .children(|ui| {
                                                    ui.text(&release.notes)
                                                        .text_sm()
                                                        .text_color(p.t2);
                                                });
                                        });
                                });
                        }

                        if self.update_state.downloading {
                            let frac = if total > 0 {
                                Some((downloaded as f64 / total as f64).clamp(0.0, 1.0))
                            } else {
                                None
                            };
                            ui.progress(frac);
                            let prog_label = if total > 0 {
                                format!(
                                    "正在下载 {} / {}",
                                    format_bytes(downloaded),
                                    format_bytes(total)
                                )
                            } else {
                                format!("正在下载 {}", format_bytes(downloaded))
                            };
                            ui.text(prog_label).text_sm().text_color(p.t2);
                        } else if self.update_state.installing {
                            ui.progress(None);
                            ui.text("正在校验并安装，即将自动重启...")
                                .text_sm()
                                .text_color(p.t2);
                        }

                        if let Some(ref err) = err_text {
                            ui.text(err).text_sm().text_color(p.danger);
                        }

                        ui.row()
                            .style(Style::row().w_fill().items_center().gap(8.0).pt(4.0))
                            .children(|ui| {
                                if !busy && ui.button("跳过此版本").ghost().small().clicked() {
                                    skip_version = true;
                                    ui.close_dialog(UPDATE_DIALOG_KEY);
                                }
                                ui.spacer();
                                if ui
                                    .button("发布页")
                                    .ghost()
                                    .small()
                                    .icon(IconName::ExternalLink)
                                    .clicked()
                                {
                                    open_release_page = true;
                                }
                                if release.asset.is_some() {
                                    if ui
                                        .button(if busy { "更新中" } else { "立即更新" })
                                        .primary()
                                        .small()
                                        .loading(busy)
                                        .clicked()
                                    {
                                        start_install = true;
                                    }
                                } else if ui.button("前往下载").primary().small().clicked() {
                                    open_release_page = true;
                                }
                            });
                    });
            });

        if skip_version {
            self.update_state.error = None;
            self.settings.skipped_update_version = Some(release.version);
            let _ = self.settings.save(&self.data_dir);
        }
        if open_release_page {
            if let Err(err) = platform::open_url(&release.html_url) {
                self.show_toast_tone(err, Tone::Danger);
            }
        }
        if start_install {
            self.spawn_download_and_install_update();
        }
    }
}

impl Drop for CicadaApp {
    fn drop(&mut self) {
        self.cleanup_on_exit();
    }
}

impl App for CicadaApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        self.init_runtime(app);
        self.drain_events(app);
    }

    fn close_requested(&mut self, window: Window) -> bool {
        if window == Window::MAIN {
            self.close_main_window(None);
            if self.tray.is_none() {
                self.pending_quit = true;
            }
        } else if window == Self::popover_window() {
            self.close_popover(None);
        }
        true
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        if ui.window() == Self::popover_window() {
            self.render_popover_ui(ui);
        } else {
            self.render_main_ui(ui);
        }
    }
}

fn compact_nav_btn(
    ui: &mut Ui<'_>,
    p: crate::ui::theme::Palette,
    current: &mut NavTab,
    target: NavTab,
    icon: IconName,
    tooltip: &str,
) {
    let active = *current == target;
    let mut clicked = false;
    ui.row()
        .style(Style::row().w_fill().items_center().justify_center().gap(3.0))
        .children(|ui| {
            let bar_color = if active { p.accent } else { p.s1.alpha(0.0) };
            ui.canvas(2.0, 14.0).pointer_events_none().paint(|pt| {
                pt.rounded(cpui::Rect::new(0.0, 0.0, 2.0, 14.0), 1.0, bar_color);
            });
            if ui
                .button("")
                .ghost()
                .icon(icon)
                .tooltip(tooltip)
                .clicked()
            {
                clicked = true;
            }
            ui.canvas(2.0, 14.0).pointer_events_none().paint(|_| {});
        });
    if clicked {
        *current = target;
    }
}

pub fn run_app() -> Result<(), cpui::Error> {
    let start_appearance = std::env::args().any(|a| a == "--appearance");
    let start_onboarding = std::env::args().any(|a| a == "--onboarding");
    let data_dir = default_data_dir();
    let guard = match acquire_single_instance(&data_dir) {
        Ok(AcquireOutcome::Primary(g)) => Some(g),
        Ok(AcquireOutcome::ForwardedToExisting) => return Ok(()),
        Err(err) => {
            eprintln!("[cicada] single-instance error: {err}");
            return Ok(());
        }
    };

    platform::disable_autofill();

    let app = CicadaApp::new(
        data_dir.clone(),
        guard,
        start_appearance,
        start_onboarding,
    );
    let is_glass = app.settings.panel_style == PanelStyle::LiquidGlass;
    let (light, dark) = themes_for_style(
        app.settings.theme_mode,
        app.settings.accent_preset,
        app.settings.panel_style,
    );
    let font_set = build_font_set(
        &data_dir,
        app.settings.ui_font.as_deref(),
        app.settings.mono_font.as_deref(),
    );
    #[allow(unused_mut)]
    let mut options = Options::new(APP_NAME)
        .app_id(APP_ID)
        .transparent(is_glass)
        .themes(light, dark)
        .fonts(font_set);
    #[cfg(target_os = "macos")]
    {
        options = options.integrated_title_bar(true);
    }
    #[cfg(not(target_os = "macos"))]
    {
        options = options.decorations(false);
        if let Some(icon) = app_window_icon() {
            options = options.icon(icon);
        }
    }

    cpui::run_in_background(options, app)
}
