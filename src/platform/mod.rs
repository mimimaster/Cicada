pub mod instance;
pub mod tray_icon;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod tun_macos;

#[cfg(target_os = "windows")]
pub mod tun_windows;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod tun_linux;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use std::path::Path;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use cpui::Waker;

use crate::contracts::{LiveRates, ProxyMode};

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use crate::contracts::ThemeMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    TogglePopover,
    ToggleMainWindow,
    OpenUpdate,
    SetMode(ProxyMode),
    ToggleSystemProxy,
    ToggleTun,
    Quit,
}

#[derive(Debug, Clone)]
pub struct TrayStatus {
    pub mode: ProxyMode,
    pub system_proxy: bool,
    pub tun_enabled: bool,
    pub show_speed: bool,
    pub connected: bool,
    pub main_window_open: bool,
    pub rates: LiveRates,
}

#[cfg(target_os = "macos")]
pub use macos::{
    apply_system_proxy, apply_window_material, clear_system_proxy, configure_main_window,
    configure_popover_window, copy_text_to_clipboard, disable_autofill, extract_app_icon_png,
    extract_app_icon_rgba, is_system_proxy_enabled, open_path, open_url, release_memory_pressure,
    send_system_notification, set_accessory_activation_policy, set_dock_visible,
    set_window_appearance, set_window_opacity, titlebar_metrics, MacTray as PlatformTray,
};

#[cfg(target_os = "macos")]
pub use tun_macos::{
    install_and_start_tun_service, tun_service_installed, tun_service_running,
    uninstall_tun_service,
};

#[cfg(target_os = "windows")]
pub use windows::{
    apply_system_proxy, apply_window_material, clear_system_proxy, configure_main_window,
    configure_popover_window, copy_text_to_clipboard, disable_autofill, extract_app_icon_png,
    extract_app_icon_rgba, is_system_proxy_enabled, open_path, open_url, release_memory_pressure,
    send_system_notification, set_accessory_activation_policy, set_dock_visible,
    set_window_appearance, set_window_opacity, titlebar_metrics, WindowsTray as PlatformTray,
};

#[cfg(target_os = "windows")]
pub use tun_windows::{
    install_and_start_tun_service, tun_service_installed, tun_service_running,
    uninstall_tun_service,
};

#[cfg(target_os = "linux")]
pub use linux::{
    apply_system_proxy, apply_window_material, clear_system_proxy, configure_main_window,
    configure_popover_window, copy_text_to_clipboard, disable_autofill, extract_app_icon_png,
    extract_app_icon_rgba, is_system_proxy_enabled, open_path, open_url, release_memory_pressure,
    send_system_notification, set_accessory_activation_policy, set_dock_visible,
    set_window_appearance, set_window_opacity, titlebar_metrics, LinuxTray as PlatformTray,
};

#[cfg(target_os = "linux")]
pub use tun_linux::{
    install_and_start_tun_service, tun_service_installed, tun_service_running,
    uninstall_tun_service,
};

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub struct PlatformTray;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl PlatformTray {
    pub fn install(_waker: Waker, _status: &TrayStatus) -> Result<Self, String> {
        Ok(Self)
    }

    pub fn update_status(&self, _status: &TrayStatus) {}

    pub fn drain_events(&self) -> Vec<TrayEvent> {
        Vec::new()
    }

    pub fn popover_origin(&self, _pop_w: f64, _pop_h: f64) -> Option<(f64, f64)> {
        None
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn configure_main_window(
    _handle: cpui::raw_window_handle::RawWindowHandle,
    _mode: ThemeMode,
    _glass: bool,
    _opacity: f64,
) {
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn apply_window_material(
    _handle: cpui::raw_window_handle::RawWindowHandle,
    _glass: bool,
    _corner_radius: f64,
) {
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn titlebar_metrics(_handle: cpui::raw_window_handle::RawWindowHandle) -> Option<(f32, f32, f32)> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn set_window_appearance(_handle: cpui::raw_window_handle::RawWindowHandle, _mode: ThemeMode) {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn set_window_opacity(_handle: cpui::raw_window_handle::RawWindowHandle, _alpha: f64) {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn configure_popover_window(
    _handle: cpui::raw_window_handle::RawWindowHandle,
    _corner_radius: f64,
    _mode: ThemeMode,
    _glass: bool,
    _opacity: f64,
) {
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn disable_autofill() {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn release_memory_pressure() {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn set_dock_visible(_visible: bool) {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn set_accessory_activation_policy() {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn apply_system_proxy(_port: u16, _bypass: &[String]) -> Result<(), String> {
    Err("当前平台暂未实现系统代理设置".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn is_system_proxy_enabled() -> Option<bool> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn clear_system_proxy() -> Result<(), String> {
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn extract_app_icon_rgba(_app_path: &str, _size_px: u32) -> Option<Vec<u8>> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn extract_app_icon_png(_app_path: &str, _size_px: u32) -> Option<Vec<u8>> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn open_path(_path: &Path) -> Result<(), String> {
    Err("当前平台暂未实现打开文件".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn open_url(_url: &str) -> Result<(), String> {
    Err("当前平台暂未实现打开链接".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn send_system_notification(_title: &str, _body: &str) {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn copy_text_to_clipboard(_text: &str) -> Result<(), String> {
    Err("当前平台暂未实现剪贴板复制".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn tun_service_installed() -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn tun_service_running() -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn install_and_start_tun_service(
    _bin: &Path,
    _data_dir: &Path,
    _cfg: &Path,
) -> Result<(), String> {
    Err("当前平台暂未实现提权 TUN 服务".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn uninstall_tun_service() -> Result<(), String> {
    Ok(())
}
