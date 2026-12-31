use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use cpui::raw_window_handle::RawWindowHandle;
use cpui::Waker;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem};
use ksni::{Icon, MenuItem, ToolTip, Tray};

use crate::contracts::{ProxyMode, ThemeMode};
use crate::platform::tray_icon::{render_tray_rgba, tray_icon_state_code, tray_tooltip_text};
use crate::platform::{TrayEvent, TrayStatus};

struct LinuxTrayState {
    events: Arc<Mutex<Vec<TrayEvent>>>,
    waker: Waker,
    status: TrayStatus,
    cached_icons: [Vec<Icon>; 5],
}

impl LinuxTrayState {
    fn new(events: Arc<Mutex<Vec<TrayEvent>>>, waker: Waker, status: TrayStatus) -> Self {
        let cached_icons = std::array::from_fn(|state| {
            let (w, h, rgba) = render_tray_rgba(state as u8, true);
            // StatusNotifierItem `IconPixmap` requires network byte order (big-endian ARGB32).
            let mut argb = Vec::with_capacity(rgba.len());
            for px in rgba.as_chunks::<4>().0 {
                argb.push(px[3]);
                argb.push(px[0]);
                argb.push(px[1]);
                argb.push(px[2]);
            }
            vec![Icon {
                width: w as i32,
                height: h as i32,
                data: argb,
            }]
        });
        Self {
            events,
            waker,
            status,
            cached_icons,
        }
    }

    fn emit(&self, ev: TrayEvent) {
        if let Ok(mut q) = self.events.lock() {
            q.push(ev);
        }
        self.waker.wake();
    }
}

impl Tray for LinuxTrayState {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        crate::contracts::APP_ID.to_string()
    }

    fn title(&self) -> String {
        let state = tray_icon_state_code(&self.status);
        tray_tooltip_text(state, self.status.mode)
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let idx = (tray_icon_state_code(&self.status) as usize).min(4);
        self.cached_icons[idx].clone()
    }

    fn tool_tip(&self) -> ToolTip {
        let state = tray_icon_state_code(&self.status);
        ToolTip {
            title: tray_tooltip_text(state, self.status.mode),
            description: String::new(),
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.emit(TrayEvent::ToggleMainWindow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let toggle_label = if self.status.main_window_open {
            "隐藏主窗口"
        } else {
            "打开主窗口"
        };
        let selected_mode = match self.status.mode {
            ProxyMode::Rule => 0,
            ProxyMode::Global => 1,
            ProxyMode::Direct => 2,
        };

        vec![
            StandardItem {
                label: toggle_label.to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayEvent::ToggleMainWindow)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            RadioGroup {
                selected: selected_mode,
                select: Box::new(|this: &mut Self, idx| {
                    let mode = match idx {
                        1 => ProxyMode::Global,
                        2 => ProxyMode::Direct,
                        _ => ProxyMode::Rule,
                    };
                    this.emit(TrayEvent::SetMode(mode));
                }),
                options: vec![
                    RadioItem {
                        label: "规则模式".to_string(),
                        ..Default::default()
                    },
                    RadioItem {
                        label: "全局模式".to_string(),
                        ..Default::default()
                    },
                    RadioItem {
                        label: "直连模式".to_string(),
                        ..Default::default()
                    },
                ],
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: "系统代理".to_string(),
                checked: self.status.system_proxy,
                activate: Box::new(|this: &mut Self| this.emit(TrayEvent::ToggleSystemProxy)),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "TUN 模式".to_string(),
                checked: self.status.tun_enabled,
                activate: Box::new(|this: &mut Self| this.emit(TrayEvent::ToggleTun)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "退出 Cicada".to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayEvent::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub struct LinuxTray {
    events: Arc<Mutex<Vec<TrayEvent>>>,
    handle: ksni::blocking::Handle<LinuxTrayState>,
    last_key: Mutex<(u8, ProxyMode, bool, bool, bool)>,
}

impl LinuxTray {
    pub fn install(waker: Waker, status: &TrayStatus) -> Result<Self, String> {
        let events: Arc<Mutex<Vec<TrayEvent>>> = Arc::default();
        let tray = LinuxTrayState::new(Arc::clone(&events), waker, status.clone());
        let handle = tray
            .spawn()
            .map_err(|e| format!("注册 Linux StatusNotifierItem 托盘失败: {e}"))?;
        let key = status_key(status);
        Ok(Self {
            events,
            handle,
            last_key: Mutex::new(key),
        })
    }

    pub fn update_status(&self, status: &TrayStatus) {
        let key = status_key(status);
        if let Ok(mut last) = self.last_key.lock() {
            if *last == key {
                return;
            }
            *last = key;
        }
        let next = status.clone();
        self.handle.update(move |tray| {
            tray.status = next;
        });
    }

    pub fn drain_events(&self) -> Vec<TrayEvent> {
        if let Ok(mut q) = self.events.lock() {
            std::mem::take(&mut *q)
        } else {
            Vec::new()
        }
    }

    pub fn popover_origin(&self, _pop_w: f64, _pop_h: f64) -> Option<(f64, f64)> {
        None
    }
}

impl Drop for LinuxTray {
    fn drop(&mut self) {
        let _ = self.handle.shutdown();
    }
}

fn status_key(s: &TrayStatus) -> (u8, ProxyMode, bool, bool, bool) {
    (
        tray_icon_state_code(s),
        s.mode,
        s.system_proxy,
        s.tun_enabled,
        s.main_window_open,
    )
}

pub fn configure_main_window(
    _handle: RawWindowHandle,
    _mode: ThemeMode,
    _glass: bool,
    _opacity: f64,
) {
}

pub fn apply_window_material(_handle: RawWindowHandle, _glass: bool, _corner_radius: f64) {}

pub fn titlebar_metrics(_handle: RawWindowHandle) -> Option<(f32, f32, f32)> {
    Some((0.0, 18.0, 36.0))
}

pub fn set_window_appearance(_handle: RawWindowHandle, _mode: ThemeMode) {}

pub fn set_window_opacity(_handle: RawWindowHandle, _alpha: f64) {}

pub fn configure_popover_window(
    _handle: RawWindowHandle,
    _corner_radius: f64,
    _mode: ThemeMode,
    _glass: bool,
    _opacity: f64,
) {
}

pub fn disable_autofill() {}

pub fn release_memory_pressure() {}

pub fn set_dock_visible(_visible: bool) {}

pub fn set_accessory_activation_policy() {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DesktopEnv {
    Gnome,
    Kde,
    Other,
}

fn detect_desktop_env() -> DesktopEnv {
    let raw = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    if raw.contains("kde") || raw.contains("plasma") {
        DesktopEnv::Kde
    } else if raw.contains("gnome")
        || raw.contains("ubuntu")
        || raw.contains("cinnamon")
        || raw.contains("mate")
        || raw.contains("budgie")
        || raw.contains("pantheon")
    {
        DesktopEnv::Gnome
    } else {
        DesktopEnv::Other
    }
}

pub fn apply_system_proxy(port: u16, bypass: &[String]) -> Result<(), String> {
    let port_str = port.to_string();
    match detect_desktop_env() {
        DesktopEnv::Kde => apply_kde_proxy(&port_str, bypass),
        DesktopEnv::Gnome => apply_gnome_proxy(&port_str, bypass),
        DesktopEnv::Other => {
            if apply_gnome_proxy(&port_str, bypass).is_ok()
                || apply_kde_proxy(&port_str, bypass).is_ok()
            {
                Ok(())
            } else {
                Err(
                    "未检测到 GNOME/KDE 系统代理接口，建议使用 TUN 模式或手动设置环境变量"
                        .to_string(),
                )
            }
        }
    }
}

pub fn clear_system_proxy() -> Result<(), String> {
    match detect_desktop_env() {
        DesktopEnv::Kde => clear_kde_proxy(),
        DesktopEnv::Gnome => clear_gnome_proxy(),
        DesktopEnv::Other => {
            let _ = clear_gnome_proxy();
            let _ = clear_kde_proxy();
            Ok(())
        }
    }
}

pub fn is_system_proxy_enabled() -> Option<bool> {
    match detect_desktop_env() {
        DesktopEnv::Kde => is_kde_proxy_enabled(),
        DesktopEnv::Gnome => is_gnome_proxy_enabled(),
        DesktopEnv::Other => is_gnome_proxy_enabled().or_else(is_kde_proxy_enabled),
    }
}

fn apply_gnome_proxy(port: &str, bypass: &[String]) -> Result<(), String> {
    let bypass_gvariant = format!(
        "[{}]",
        bypass
            .iter()
            .map(|s| format!("'{}'", s.replace('\'', "")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let cmds: &[&[&str]] = &[
        &["set", "org.gnome.system.proxy", "mode", "manual"],
        &["set", "org.gnome.system.proxy.http", "host", "127.0.0.1"],
        &["set", "org.gnome.system.proxy.http", "port", port],
        &["set", "org.gnome.system.proxy.https", "host", "127.0.0.1"],
        &["set", "org.gnome.system.proxy.https", "port", port],
        &["set", "org.gnome.system.proxy.socks", "host", "127.0.0.1"],
        &["set", "org.gnome.system.proxy.socks", "port", port],
        &[
            "set",
            "org.gnome.system.proxy",
            "ignore-hosts",
            &bypass_gvariant,
        ],
    ];
    for args in cmds {
        let out = Command::new("gsettings")
            .args(*args)
            .output()
            .map_err(|e| format!("调用 gsettings 失败: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "gsettings 设置失败: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    Ok(())
}

fn clear_gnome_proxy() -> Result<(), String> {
    let out = Command::new("gsettings")
        .args(["set", "org.gnome.system.proxy", "mode", "none"])
        .output()
        .map_err(|e| format!("调用 gsettings 失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "关闭 GNOME 系统代理失败: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn is_gnome_proxy_enabled() -> Option<bool> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.system.proxy", "mode"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Some(text.trim().trim_matches('\'') == "manual")
}

fn kwrite_bin() -> &'static str {
    if Command::new("kwriteconfig6")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
    {
        "kwriteconfig6"
    } else {
        "kwriteconfig5"
    }
}

fn kread_bin() -> &'static str {
    if Command::new("kreadconfig6")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
    {
        "kreadconfig6"
    } else {
        "kreadconfig5"
    }
}

fn apply_kde_proxy(port: &str, bypass: &[String]) -> Result<(), String> {
    let kw = kwrite_bin();
    let http_val = format!("http://127.0.0.1:{port}");
    let socks_val = format!("socks://127.0.0.1:{port}");
    let no_proxy = bypass.join(",");
    let entries: &[(&str, &str)] = &[
        ("ProxyType", "1"),
        ("httpProxy", &http_val),
        ("httpsProxy", &http_val),
        ("socksProxy", &socks_val),
        ("NoProxyFor", &no_proxy),
    ];
    for (key, val) in entries {
        let out = Command::new(kw)
            .args([
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                key,
                val,
            ])
            .output()
            .map_err(|e| format!("调用 {kw} 失败: {e}"))?;
        if !out.status.success() {
            return Err(format!("写入 KDE 代理配置失败 ({key})"));
        }
    }
    notify_kde_proxy_changed();
    Ok(())
}

fn clear_kde_proxy() -> Result<(), String> {
    let kw = kwrite_bin();
    let out = Command::new(kw)
        .args([
            "--file",
            "kioslaverc",
            "--group",
            "Proxy Settings",
            "--key",
            "ProxyType",
            "0",
        ])
        .output()
        .map_err(|e| format!("调用 {kw} 失败: {e}"))?;
    if out.status.success() {
        notify_kde_proxy_changed();
        Ok(())
    } else {
        Err("关闭 KDE 系统代理失败".to_string())
    }
}

fn is_kde_proxy_enabled() -> Option<bool> {
    let kr = kread_bin();
    let out = Command::new(kr)
        .args([
            "--file",
            "kioslaverc",
            "--group",
            "Proxy Settings",
            "--key",
            "ProxyType",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim() == "1")
}

fn notify_kde_proxy_changed() {
    let _ = Command::new("dbus-send")
        .args([
            "--type=signal",
            "/KIO/Scheduler",
            "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
            "string:",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn extract_app_icon_rgba(_app_path: &str, _size_px: u32) -> Option<Vec<u8>> {
    None
}

pub fn extract_app_icon_png(_app_path: &str, _size_px: u32) -> Option<Vec<u8>> {
    None
}

pub fn open_path(path: &Path) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("调用 xdg-open 失败: {e}"))
}

pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("仅支持打开 http/https 链接".to_string());
    }
    Command::new("xdg-open")
        .arg(trimmed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法打开链接: {e}"))
}

pub fn send_system_notification(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "Cicada", "--", title, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|s| s.success()) {
                return Ok(());
            }
        }
    }
    Err("未找到 wl-copy / xclip / xsel 剪贴板工具".to_string())
}
