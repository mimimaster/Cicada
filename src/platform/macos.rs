use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use cpui::raw_window_handle::RawWindowHandle;
use cpui::Waker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSEventMask, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::NSString;

use crate::contracts::{format_bytes_compact, ProxyMode, ThemeMode};
use crate::platform::{TrayEvent, TrayStatus};

const TRAY_ICON_PNG: &[u8] = include_bytes!("../../assets/tray-icon-36.png");
const DOCK_ICON_PNG: &[u8] = include_bytes!("../../assets/app-icon-144.png");

extern "C" {
    fn cicada_free_buffer(ptr: *mut u8);
    fn cicada_disable_autofill();
    fn cicada_release_memory_pressure();
    fn cicada_set_dock_visible(visible: c_int, fallback_icon_png: *const u8, fallback_icon_len: usize);
    fn cicada_set_tray_icon_state(
        button_ptr: *mut c_void,
        png_bytes: *const u8,
        png_len: usize,
        state: c_int,
    );
    fn cicada_is_system_proxy_enabled() -> c_int;
    fn cicada_extract_app_icon_rgba(
        app_path: *const c_char,
        size_px: u32,
        out_rgba: *mut *mut u8,
        out_len: *mut usize,
    ) -> c_int;
    fn cicada_extract_app_icon_png(
        app_path: *const c_char,
        size_px: u32,
        out_png: *mut *mut u8,
        out_len: *mut usize,
    ) -> c_int;
    fn cicada_open_path(path: *const c_char) -> c_int;
    fn cicada_copy_text(utf8: *const c_char) -> c_int;
    fn cicada_enable_first_mouse(ns_view_ptr: *mut c_void);
    fn cicada_set_window_appearance(ns_view_ptr: *mut c_void, theme_mode: c_int);
    fn cicada_apply_window_material(ns_view_ptr: *mut c_void, enable_glass: c_int, corner_radius: f64);
    fn cicada_set_window_opacity(ns_view_ptr: *mut c_void, alpha: f64);
    fn cicada_titlebar_metrics(
        ns_view_ptr: *mut c_void,
        out_left: *mut f64,
        out_center_y: *mut f64,
        out_height: *mut f64,
    ) -> c_int;
    fn cicada_configure_popover_window(ns_view_ptr: *mut c_void, corner_radius: f64);
    fn cicada_status_button_popover_origin(
        button_ptr: *mut c_void,
        pop_w: f64,
        pop_h: f64,
        out_x: *mut f64,
        out_y: *mut f64,
    ) -> c_int;
}

fn theme_mode_code(mode: ThemeMode) -> c_int {
    match mode {
        ThemeMode::System => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    }
}

pub fn configure_main_window(
    handle: RawWindowHandle,
    mode: ThemeMode,
    glass: bool,
    opacity: f64,
) {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return;
    };
    let view_ptr = appkit.ns_view.as_ptr();
    unsafe {
        cicada_enable_first_mouse(view_ptr);
        cicada_set_window_appearance(view_ptr, theme_mode_code(mode));
        cicada_apply_window_material(view_ptr, if glass { 1 } else { 0 }, 0.0);
        cicada_set_window_opacity(view_ptr, opacity);
    }
}

pub fn apply_window_material(handle: RawWindowHandle, glass: bool, corner_radius: f64) {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return;
    };
    unsafe {
        cicada_apply_window_material(
            appkit.ns_view.as_ptr(),
            if glass { 1 } else { 0 },
            corner_radius,
        );
    }
}

pub fn titlebar_metrics(handle: RawWindowHandle) -> Option<(f32, f32, f32)> {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return None;
    };
    let mut left = 0.0_f64;
    let mut center_y = 0.0_f64;
    let mut height = 0.0_f64;
    let rc = unsafe {
        cicada_titlebar_metrics(
            appkit.ns_view.as_ptr(),
            &mut left,
            &mut center_y,
            &mut height,
        )
    };
    if rc == 0 && height > 0.0 {
        Some((left as f32, center_y as f32, height as f32))
    } else {
        None
    }
}

pub fn set_window_appearance(handle: RawWindowHandle, mode: ThemeMode) {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return;
    };
    unsafe {
        cicada_set_window_appearance(appkit.ns_view.as_ptr(), theme_mode_code(mode));
    }
}

pub fn set_window_opacity(handle: RawWindowHandle, alpha: f64) {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return;
    };
    unsafe {
        cicada_set_window_opacity(appkit.ns_view.as_ptr(), alpha);
    }
}

pub fn configure_popover_window(
    handle: RawWindowHandle,
    corner_radius: f64,
    mode: ThemeMode,
    glass: bool,
    opacity: f64,
) {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return;
    };
    let view_ptr = appkit.ns_view.as_ptr();
    unsafe {
        cicada_enable_first_mouse(view_ptr);
        cicada_set_window_appearance(view_ptr, theme_mode_code(mode));
        cicada_configure_popover_window(view_ptr, corner_radius);
        cicada_apply_window_material(view_ptr, if glass { 1 } else { 0 }, corner_radius);
        cicada_set_window_opacity(view_ptr, opacity);
    }
}

pub fn disable_autofill() {
    unsafe { cicada_disable_autofill() };
}

pub fn release_memory_pressure() {
    unsafe { cicada_release_memory_pressure() };
}

/// Shows the app icon in the macOS Dock while the main window is open (`Regular`),
/// and hides it from the Dock when closed (`Accessory`) while keeping the menu bar tray alive.
pub fn set_dock_visible(visible: bool) {
    unsafe {
        cicada_set_dock_visible(
            if visible { 1 } else { 0 },
            DOCK_ICON_PNG.as_ptr(),
            DOCK_ICON_PNG.len(),
        );
    }
}

/// Pure menu-bar accessory mode: no Dock icon.
pub fn set_accessory_activation_policy() {
    set_dock_visible(false);
}

pub fn extract_app_icon_rgba(app_path: &str, size_px: u32) -> Option<Vec<u8>> {
    let c_path = CString::new(app_path).ok()?;
    let mut out_ptr: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let rc = unsafe {
        cicada_extract_app_icon_rgba(c_path.as_ptr(), size_px, &mut out_ptr, &mut out_len)
    };
    if rc != 0 || out_ptr.is_null() || out_len != (size_px as usize) * (size_px as usize) * 4 {
        if !out_ptr.is_null() {
            unsafe { cicada_free_buffer(out_ptr) };
        }
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
    unsafe { cicada_free_buffer(out_ptr) };
    Some(bytes)
}

pub fn extract_app_icon_png(app_path: &str, size_px: u32) -> Option<Vec<u8>> {
    let c_path = CString::new(app_path).ok()?;
    let mut out_ptr: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let rc = unsafe {
        cicada_extract_app_icon_png(c_path.as_ptr(), size_px, &mut out_ptr, &mut out_len)
    };
    if rc != 0 || out_ptr.is_null() || out_len == 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
    unsafe { cicada_free_buffer(out_ptr) };
    Some(bytes)
}

pub fn open_path(path: &Path) -> Result<(), String> {
    let c_path =
        CString::new(path.to_string_lossy().as_bytes()).map_err(|e| format!("无效路径: {e}"))?;
    let rc = unsafe { cicada_open_path(c_path.as_ptr()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("无法打开 {} (code {rc})", path.display()))
    }
}

pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("仅支持打开 http/https 链接".to_string());
    }
    Command::new("open")
        .arg(trimmed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法打开链接: {e}"))
}

pub fn send_system_notification(title: &str, body: &str) {
    let esc = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace(['\r', '\n'], " ")
    };
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(title)
    );
    let _ = Command::new("osascript")
        .args(["-e", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let c_text = CString::new(text).map_err(|e| format!("无效文本: {e}"))?;
    let rc = unsafe { cicada_copy_text(c_text.as_ptr()) };
    if rc == 0 {
        Ok(())
    } else {
        Err("写入剪贴板失败".to_string())
    }
}

fn active_network_services() -> Vec<String> {
    let Ok(out) = Command::new("networksetup")
        .arg("-listallnetworkservices")
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .skip(1)
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('*'))
        .map(String::from)
        .collect()
}

pub fn apply_system_proxy(port: u16, bypass: &[String]) -> Result<(), String> {
    let port_str = port.to_string();
    let services = active_network_services();
    if services.is_empty() {
        return Err("未找到活跃网络服务".to_string());
    }
    std::thread::scope(|s| {
        for svc in &services {
            let port_ref = port_str.as_str();
            s.spawn(move || {
                let _ = Command::new("networksetup")
                    .args(["-setwebproxy", svc, "127.0.0.1", port_ref])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setsecurewebproxy", svc, "127.0.0.1", port_ref])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setsocksfirewallproxy", svc, "127.0.0.1", port_ref])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setwebproxystate", svc, "on"])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setsecurewebproxystate", svc, "on"])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setsocksfirewallproxystate", svc, "on"])
                    .status();
                if !bypass.is_empty() {
                    let mut cmd = Command::new("networksetup");
                    cmd.arg("-setproxybypassdomains").arg(svc);
                    for d in bypass {
                        cmd.arg(d);
                    }
                    let _ = cmd.status();
                }
            });
        }
    });
    Ok(())
}

pub fn is_system_proxy_enabled() -> Option<bool> {
    match unsafe { cicada_is_system_proxy_enabled() } {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

pub fn clear_system_proxy() -> Result<(), String> {
    let services = active_network_services();
    std::thread::scope(|s| {
        for svc in &services {
            s.spawn(move || {
                let _ = Command::new("networksetup")
                    .args(["-setwebproxystate", svc, "off"])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setsecurewebproxystate", svc, "off"])
                    .status();
                let _ = Command::new("networksetup")
                    .args(["-setsocksfirewallproxystate", svc, "off"])
                    .status();
            });
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// NSStatusItem tray
// ---------------------------------------------------------------------------

struct TrayIvars {
    events: Arc<Mutex<Vec<TrayEvent>>>,
    waker: Waker,
    status_item: RefCell<Option<Retained<NSStatusItem>>>,
    menu: RefCell<Option<Retained<NSMenu>>>,
    mtm: MainThreadMarker,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CicadaTrayTarget"]
    #[ivars = TrayIvars]
    struct TrayTarget;

    unsafe impl NSObjectProtocol for TrayTarget {}

    impl TrayTarget {
        #[unsafe(method(onStatusClick:))]
        fn on_status_click(&self, _sender: &AnyObject) {
            let app = NSApplication::sharedApplication(self.ivars().mtm);
            let is_right_or_ctrl = app.currentEvent().is_some_and(|ev| {
                let ty = ev.r#type();
                let mods = ev.modifierFlags();
                ty == NSEventType::RightMouseUp
                    || ty == NSEventType::RightMouseDown
                    || mods.contains(NSEventModifierFlags::Control)
            });
            if is_right_or_ctrl {
                if let (Some(item), Some(menu)) = (
                    self.ivars().status_item.borrow().as_ref(),
                    self.ivars().menu.borrow().as_ref(),
                ) {
                    #[allow(deprecated)]
                    item.popUpStatusItemMenu(menu);
                }
                return;
            }
            if let Ok(mut queue) = self.ivars().events.lock() {
                queue.push(TrayEvent::TogglePopover);
            }
            self.ivars().waker.wake();
        }

        #[unsafe(method(onMenuItem:))]
        fn on_menu_item(&self, sender: &NSMenuItem) {
            let Some(obj) = sender.representedObject() else {
                return;
            };
            let ns_str = unsafe { &*(Retained::as_ptr(&obj) as *const NSString) };
            let ev = match ns_str.to_string().as_str() {
                "open" => Some(TrayEvent::ToggleMainWindow),
                "mode-rule" => Some(TrayEvent::SetMode(ProxyMode::Rule)),
                "mode-global" => Some(TrayEvent::SetMode(ProxyMode::Global)),
                "mode-direct" => Some(TrayEvent::SetMode(ProxyMode::Direct)),
                "sysproxy" => Some(TrayEvent::ToggleSystemProxy),
                "tun" => Some(TrayEvent::ToggleTun),
                "quit" => Some(TrayEvent::Quit),
                _ => None,
            };
            if let Some(ev) = ev {
                if let Ok(mut queue) = self.ivars().events.lock() {
                    queue.push(ev);
                }
                self.ivars().waker.wake();
            }
        }
    }
);

pub struct MacTray {
    events: Arc<Mutex<Vec<TrayEvent>>>,
    item: Retained<NSStatusItem>,
    target: Retained<TrayTarget>,
    last_menu_key: RefCell<(ProxyMode, bool, bool, bool)>,
    last_icon_key: RefCell<Option<(c_int, ProxyMode)>>,
    last_title: RefCell<String>,
    mtm: MainThreadMarker,
}

fn tray_icon_state_code(status: &TrayStatus) -> c_int {
    if !status.connected {
        0
    } else if status.tun_enabled && status.system_proxy {
        4
    } else if status.tun_enabled {
        3
    } else if status.system_proxy {
        2
    } else {
        1
    }
}

fn tray_tooltip_text(state: c_int, mode: ProxyMode) -> String {
    match state {
        0 => "Cicada · 未连接".to_string(),
        2 => format!("Cicada · 系统代理（{}）", mode.label()),
        3 => format!("Cicada · TUN 模式（{}）", mode.label()),
        4 => format!("Cicada · 系统代理 + TUN（{}）", mode.label()),
        _ => format!("Cicada · 待机（{}）", mode.label()),
    }
}

impl MacTray {
    pub fn install(waker: Waker, status: &TrayStatus) -> Result<Self, String> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "macOS 菜单栏托盘必须在主线程创建".to_string())?;
        let events: Arc<Mutex<Vec<TrayEvent>>> = Arc::default();
        let status_bar = NSStatusBar::systemStatusBar();
        let item = status_bar.statusItemWithLength(NSVariableStatusItemLength);

        let target_alloc = mtm.alloc::<TrayTarget>().set_ivars(TrayIvars {
            events: Arc::clone(&events),
            waker,
            status_item: RefCell::new(Some(item.clone())),
            menu: RefCell::new(None),
            mtm,
        });
        let target: Retained<TrayTarget> = unsafe { msg_send![super(target_alloc), init] };

        let menu = build_menu(mtm, &target, status);
        *target.ivars().menu.borrow_mut() = Some(menu);

        if let Some(button) = item.button(mtm) {
            unsafe {
                button.setTarget(Some(&target));
                button.setAction(Some(sel!(onStatusClick:)));
                button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            }
        }

        let tray = Self {
            events,
            item,
            target,
            last_menu_key: RefCell::new((
                status.mode,
                status.system_proxy,
                status.tun_enabled,
                status.main_window_open,
            )),
            last_icon_key: RefCell::new(None),
            last_title: RefCell::new(String::new()),
            mtm,
        };
        tray.update_status(status);
        Ok(tray)
    }

    pub fn update_status(&self, status: &TrayStatus) {
        let menu_key = (
            status.mode,
            status.system_proxy,
            status.tun_enabled,
            status.main_window_open,
        );
        if *self.last_menu_key.borrow() != menu_key {
            let menu = build_menu(self.mtm, &self.target, status);
            *self.target.ivars().menu.borrow_mut() = Some(menu);
            *self.last_menu_key.borrow_mut() = menu_key;
        }
        if let Some(button) = self.item.button(self.mtm) {
            let icon_state = tray_icon_state_code(status);
            let icon_key = (icon_state, status.mode);
            if *self.last_icon_key.borrow() != Some(icon_key) {
                let btn_ptr: *const AnyObject = Retained::as_ptr(&button).cast();
                unsafe {
                    cicada_set_tray_icon_state(
                        btn_ptr.cast_mut().cast(),
                        TRAY_ICON_PNG.as_ptr(),
                        TRAY_ICON_PNG.len(),
                        icon_state,
                    );
                }
                let tip = NSString::from_str(&tray_tooltip_text(icon_state, status.mode));
                button.setToolTip(Some(&tip));
                *self.last_icon_key.borrow_mut() = Some(icon_key);
            }

            let mut last = self.last_title.borrow_mut();
            if status.show_speed && status.connected {
                let text = format!(
                    " ↑{} ↓{}",
                    format_bytes_compact(status.rates.up_bps),
                    format_bytes_compact(status.rates.down_bps)
                );
                if *last != text {
                    button.setTitle(&NSString::from_str(&text));
                    *last = text;
                }
            } else if !last.is_empty() {
                button.setTitle(&NSString::from_str(""));
                last.clear();
            }
        }
    }

    pub fn popover_origin(&self, pop_w: f64, pop_h: f64) -> Option<(f64, f64)> {
        let button = self.item.button(self.mtm)?;
        let ptr: *const AnyObject = Retained::as_ptr(&button).cast();
        let mut x = 0.0_f64;
        let mut y = 0.0_f64;
        let rc = unsafe {
            cicada_status_button_popover_origin(ptr.cast_mut().cast(), pop_w, pop_h, &mut x, &mut y)
        };
        if rc == 0 {
            Some((x, y))
        } else {
            None
        }
    }

    pub fn drain_events(&self) -> Vec<TrayEvent> {
        let Ok(mut guard) = self.events.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut *guard)
    }
}

impl Drop for MacTray {
    fn drop(&mut self) {
        let status_bar = NSStatusBar::systemStatusBar();
        status_bar.removeStatusItem(&self.item);
    }
}

fn build_menu(mtm: MainThreadMarker, target: &TrayTarget, status: &TrayStatus) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    let add_item = |id: &str, title: &str, checked: bool| unsafe {
        let title_ns = NSString::from_str(title);
        let key_eq = NSString::from_str("");
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &title_ns,
            Some(sel!(onMenuItem:)),
            &key_eq,
        );
        let id_ns = NSString::from_str(id);
        let obj: *const AnyObject = Retained::as_ptr(&id_ns).cast();
        if let Some(nn) = NonNull::new(obj.cast_mut()) {
            item.setRepresentedObject(Some(nn.as_ref()));
        }
        item.setTarget(Some(target));
        item.setState(if checked { 1 } else { 0 });
        menu.addItem(&item);
    };

    add_item(
        "open",
        if status.main_window_open {
            "隐藏主窗口"
        } else {
            "打开 Cicada"
        },
        false,
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("mode-rule", "规则模式", status.mode == ProxyMode::Rule);
    add_item("mode-global", "全局模式", status.mode == ProxyMode::Global);
    add_item("mode-direct", "直连模式", status.mode == ProxyMode::Direct);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("sysproxy", "系统代理", status.system_proxy);
    add_item("tun", "TUN 模式", status.tun_enabled);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("quit", "退出 Cicada", false);
    menu
}
