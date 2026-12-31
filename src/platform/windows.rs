use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use cpui::raw_window_handle::RawWindowHandle;
use cpui::Waker;
use windows_sys::Win32::Foundation::{
    GetLastError, BOOL, FALSE, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW,
    ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows_sys::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{
    SHGetFileInfoW, ShellExecuteW, Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_INFO,
    NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK,
    NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetIconInfo,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowLongPtrW, TrackPopupMenuEx, TranslateMessage, CW_USEDEFAULT, GWL_EXSTYLE, HICON,
    ICONINFO, LWA_ALPHA, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED,
};

use crate::contracts::{ProxyMode, ThemeMode};
use crate::platform::tray_icon::{render_tray_rgba, tray_icon_state_code, tray_tooltip_text};
use crate::platform::{TrayEvent, TrayStatus};

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_TRAY_SYNC: u32 = WM_APP + 2;
const WM_TRAY_NOTIFY: u32 = WM_APP + 3;
const TRAY_ICON_UID: u32 = 0xC1CA;

const CMD_TOGGLE_WINDOW: u32 = 1001;
const CMD_MODE_RULE: u32 = 1011;
const CMD_MODE_GLOBAL: u32 = 1012;
const CMD_MODE_DIRECT: u32 = 1013;
const CMD_TOGGLE_SYSPROXY: u32 = 1021;
const CMD_TOGGLE_TUN: u32 = 1022;
const CMD_QUIT: u32 = 1099;

const CF_UNICODETEXT: u32 = 13;

struct TrayShared {
    events: Mutex<Vec<TrayEvent>>,
    status: Mutex<TrayStatus>,
    pending_notification: Mutex<Option<(String, String)>>,
    waker: Waker,
    hwnd: AtomicIsize,
    taskbar_created_msg: AtomicU32,
}

static TRAY_SHARED: Mutex<Option<Arc<TrayShared>>> = Mutex::new(None);
static TRAY_ICONS: Mutex<[isize; 5]> = Mutex::new([0; 5]);
static TRAY_DARK_TASKBAR: Mutex<Option<bool>> = Mutex::new(None);

pub struct WindowsTray {
    shared: Arc<TrayShared>,
    worker: Option<JoinHandle<()>>,
}

impl WindowsTray {
    pub fn install(waker: Waker, status: &TrayStatus) -> Result<Self, String> {
        let shared = Arc::new(TrayShared {
            events: Mutex::new(Vec::new()),
            status: Mutex::new(status.clone()),
            pending_notification: Mutex::new(None),
            waker,
            hwnd: AtomicIsize::new(0),
            taskbar_created_msg: AtomicU32::new(0),
        });
        if let Ok(mut guard) = TRAY_SHARED.lock() {
            *guard = Some(Arc::clone(&shared));
        }

        let shared_bg = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("cicada-win-tray".to_string())
            .spawn(move || run_tray_message_loop(shared_bg))
            .map_err(|e| format!("启动 Windows 托盘线程失败: {e}"))?;

        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn update_status(&self, status: &TrayStatus) {
        if let Ok(mut s) = self.shared.status.lock() {
            *s = status.clone();
        }
        let hwnd = self.shared.hwnd.load(Ordering::Acquire) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_TRAY_SYNC, 0, 0);
            }
        }
    }

    pub fn drain_events(&self) -> Vec<TrayEvent> {
        if let Ok(mut q) = self.shared.events.lock() {
            std::mem::take(&mut *q)
        } else {
            Vec::new()
        }
    }

    pub fn popover_origin(&self, pop_w: f64, pop_h: f64) -> Option<(f64, f64)> {
        let hwnd = self.shared.hwnd.load(Ordering::Acquire) as HWND;
        let (anchor_x, anchor_top, scale) = unsafe {
            let dpi = if !hwnd.is_null() {
                GetDpiForWindow(hwnd)
            } else {
                96
            };
            let scale = (dpi.max(96) as f64) / 96.0;

            let mut rect: RECT = zeroed();
            let got_rect = if !hwnd.is_null() {
                let mut id: NOTIFYICONIDENTIFIER = zeroed();
                id.cbSize = size_of::<NOTIFYICONIDENTIFIER>() as u32;
                id.hWnd = hwnd;
                id.uID = TRAY_ICON_UID;
                Shell_NotifyIconGetRect(&id, &mut rect) == 0
            } else {
                false
            };

            if got_rect {
                let cx = ((rect.left + rect.right) as f64 * 0.5) / scale;
                let top = (rect.top as f64) / scale;
                (cx, top, scale)
            } else {
                let mut pt: POINT = zeroed();
                if GetCursorPos(&mut pt) != 0 {
                    (pt.x as f64 / scale, pt.y as f64 / scale, scale)
                } else {
                    return None;
                }
            }
        };

        let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) as f64 / scale };
        let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) as f64 / scale };
        let margin = 10.0;
        let mut x = anchor_x - pop_w * 0.5;
        let mut y = anchor_top - pop_h - 8.0;
        if y < margin {
            y = (anchor_top + 32.0).min(screen_h - pop_h - margin);
        }
        x = x.clamp(margin, (screen_w - pop_w - margin).max(margin));
        y = y.clamp(margin, (screen_h - pop_h - margin).max(margin));
        Some((x, y))
    }
}

impl Drop for WindowsTray {
    fn drop(&mut self) {
        let hwnd = self.shared.hwnd.swap(0, Ordering::AcqRel) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if let Ok(mut guard) = TRAY_SHARED.lock() {
            *guard = None;
        }
    }
}

fn run_tray_message_loop(shared: Arc<TrayShared>) {
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide_null("CicadaTrayWindowClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);

        let taskbar_msg = RegisterWindowMessageW(to_wide_null("TaskbarCreated").as_ptr());
        shared.taskbar_created_msg.store(taskbar_msg, Ordering::Release);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            to_wide_null("CicadaTray").as_ptr(),
            0,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        shared.hwnd.store(hwnd as isize, Ordering::Release);

        add_or_update_tray_icon(hwnd, &shared, true);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        remove_tray_icon(hwnd);
        destroy_cached_tray_icons();
        shared.hwnd.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shared = TRAY_SHARED.lock().ok().and_then(|g| g.clone());
    if let Some(ref sh) = shared {
        let tb_msg = sh.taskbar_created_msg.load(Ordering::Acquire);
        if tb_msg != 0 && msg == tb_msg {
            add_or_update_tray_icon(hwnd, sh, true);
            return 0;
        }
    }

    match msg {
        WM_TRAY_SYNC => {
            if let Some(ref sh) = shared {
                add_or_update_tray_icon(hwnd, sh, false);
            }
            0
        }
        WM_TRAY_NOTIFY => {
            if let Some(ref sh) = shared {
                if let Some((title, body)) = sh
                    .pending_notification
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                {
                    show_tray_notification(hwnd, &title, &body);
                }
            }
            0
        }
        WM_TRAY_CALLBACK => {
            let ev = (lparam & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP => {
                    if let Some(ref sh) = shared {
                        push_tray_event(sh, TrayEvent::TogglePopover);
                    }
                }
                WM_LBUTTONDBLCLK => {
                    if let Some(ref sh) = shared {
                        push_tray_event(sh, TrayEvent::ToggleMainWindow);
                    }
                }
                WM_RBUTTONUP => {
                    if let Some(ref sh) = shared {
                        show_tray_context_menu(hwnd, sh);
                    }
                }
                NIN_BALLOONUSERCLICK => {
                    if let Some(ref sh) = shared {
                        push_tray_event(sh, TrayEvent::OpenUpdate);
                    }
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn push_tray_event(shared: &TrayShared, ev: TrayEvent) {
    if let Ok(mut q) = shared.events.lock() {
        q.push(ev);
    }
    shared.waker.wake();
}

unsafe fn show_tray_context_menu(hwnd: HWND, shared: &TrayShared) {
    let status = shared
        .status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_else(|_| TrayStatus {
            mode: ProxyMode::Rule,
            system_proxy: false,
            tun_enabled: false,
            show_speed: false,
            connected: false,
            main_window_open: false,
            rates: Default::default(),
        });

    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let toggle_label = if status.main_window_open {
        "隐藏主窗口"
    } else {
        "打开主窗口"
    };
    append_menu_item(menu, CMD_TOGGLE_WINDOW, toggle_label, false);
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    append_menu_item(menu, CMD_MODE_RULE, "规则模式", status.mode == ProxyMode::Rule);
    append_menu_item(
        menu,
        CMD_MODE_GLOBAL,
        "全局模式",
        status.mode == ProxyMode::Global,
    );
    append_menu_item(
        menu,
        CMD_MODE_DIRECT,
        "直连模式",
        status.mode == ProxyMode::Direct,
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    append_menu_item(menu, CMD_TOGGLE_SYSPROXY, "系统代理", status.system_proxy);
    append_menu_item(menu, CMD_TOGGLE_TUN, "TUN 模式", status.tun_enabled);
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    append_menu_item(menu, CMD_QUIT, "退出 Cicada", false);

    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenuEx(
        menu,
        TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        hwnd,
        null(),
    ) as u32;
    DestroyMenu(menu);

    match cmd {
        CMD_TOGGLE_WINDOW => push_tray_event(shared, TrayEvent::ToggleMainWindow),
        CMD_MODE_RULE => push_tray_event(shared, TrayEvent::SetMode(ProxyMode::Rule)),
        CMD_MODE_GLOBAL => push_tray_event(shared, TrayEvent::SetMode(ProxyMode::Global)),
        CMD_MODE_DIRECT => push_tray_event(shared, TrayEvent::SetMode(ProxyMode::Direct)),
        CMD_TOGGLE_SYSPROXY => push_tray_event(shared, TrayEvent::ToggleSystemProxy),
        CMD_TOGGLE_TUN => push_tray_event(shared, TrayEvent::ToggleTun),
        CMD_QUIT => push_tray_event(shared, TrayEvent::Quit),
        _ => {}
    }
}

unsafe fn append_menu_item(menu: *mut c_void, id: u32, label: &str, checked: bool) {
    let flags = MF_STRING | if checked { MF_CHECKED } else { 0 };
    let wide = to_wide_null(label);
    AppendMenuW(menu, flags, id as usize, wide.as_ptr());
}

unsafe fn add_or_update_tray_icon(hwnd: HWND, shared: &TrayShared, is_add: bool) {
    let Ok(status) = shared.status.lock().map(|s| s.clone()) else {
        return;
    };
    let state = tray_icon_state_code(&status);
    let dark_taskbar = is_windows_taskbar_dark();
    let hicon = get_or_create_tray_hicon(state, dark_taskbar);
    let tip = tray_tooltip_text(state, status.mode);

    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_UID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_CALLBACK;
    nid.hIcon = hicon;

    let wide_tip: Vec<u16> = tip.encode_utf16().take(127).collect();
    for (dst, src) in nid.szTip.iter_mut().zip(wide_tip.iter()) {
        *dst = *src;
    }

    let action = if is_add { NIM_ADD } else { NIM_MODIFY };
    if Shell_NotifyIconW(action, &nid) == 0 && !is_add {
        Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_UID;
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_tray_notification(hwnd: HWND, title: &str, body: &str) {
    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_UID;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;

    for (dst, src) in nid
        .szInfoTitle
        .iter_mut()
        .zip(title.encode_utf16().take(63))
    {
        *dst = src;
    }
    for (dst, src) in nid.szInfo.iter_mut().zip(body.encode_utf16().take(255)) {
        *dst = src;
    }
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

pub fn send_system_notification(title: &str, body: &str) {
    let shared = TRAY_SHARED.lock().ok().and_then(|g| g.clone());
    let Some(sh) = shared else {
        return;
    };
    if let Ok(mut slot) = sh.pending_notification.lock() {
        *slot = Some((title.to_string(), body.to_string()));
    }
    let hwnd = sh.hwnd.load(Ordering::Acquire) as HWND;
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, WM_TRAY_NOTIFY, 0, 0);
        }
    }
}

fn is_windows_taskbar_dark() -> bool {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = to_wide_null("SystemUsesLightTheme");
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return true;
        }
        let mut val: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            null_mut(),
            (&mut val as *mut u32).cast(),
            &mut size,
        );
        RegCloseKey(hkey);
        if rc == 0 {
            val == 0
        } else {
            true
        }
    }
}

unsafe fn get_or_create_tray_hicon(state: u8, dark_taskbar: bool) -> HICON {
    let idx = (state as usize).min(4);
    let mut theme_guard = TRAY_DARK_TASKBAR.lock().unwrap_or_else(|e| e.into_inner());
    let mut icons = TRAY_ICONS.lock().unwrap_or_else(|e| e.into_inner());

    if *theme_guard != Some(dark_taskbar) {
        for slot in icons.iter_mut() {
            if *slot != 0 {
                DestroyIcon(*slot as HICON);
                *slot = 0;
            }
        }
        *theme_guard = Some(dark_taskbar);
    }

    if icons[idx] == 0 {
        let (w, h, rgba) = render_tray_rgba(state, dark_taskbar);
        if let Some(hicon) = create_hicon_from_rgba(w, h, &rgba) {
            icons[idx] = hicon as isize;
        }
    }
    icons[idx] as HICON
}

unsafe fn destroy_cached_tray_icons() {
    if let Ok(mut icons) = TRAY_ICONS.lock() {
        for slot in icons.iter_mut() {
            if *slot != 0 {
                DestroyIcon(*slot as HICON);
                *slot = 0;
            }
        }
    }
}

unsafe fn create_hicon_from_rgba(w: u32, h: u32, rgba: &[u8]) -> Option<HICON> {
    if w == 0 || h == 0 || rgba.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        },
        ..zeroed()
    };

    let hdc = GetDC(null_mut());
    let mut bits: *mut c_void = null_mut();
    let color_bmp: HBITMAP =
        CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    ReleaseDC(null_mut(), hdc);
    if color_bmp.is_null() || bits.is_null() {
        if !color_bmp.is_null() {
            DeleteObject(color_bmp as _);
        }
        return None;
    }

    // Write BGRA pixels directly into the 32-bit DIB section.
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(rgba.as_chunks::<4>().0.iter())
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }

    let mask_bmp = windows_sys::Win32::Graphics::Gdi::CreateBitmap(
        w as i32,
        h as i32,
        1,
        1,
        null(),
    );
    let info = ICONINFO {
        fIcon: TRUE,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = CreateIconIndirect(&info);
    DeleteObject(color_bmp as _);
    if !mask_bmp.is_null() {
        DeleteObject(mask_bmp as _);
    }
    if hicon.is_null() {
        None
    } else {
        Some(hicon)
    }
}

fn hwnd_from_handle(handle: RawWindowHandle) -> Option<HWND> {
    match handle {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as HWND),
        _ => None,
    }
}

pub fn configure_main_window(handle: RawWindowHandle, mode: ThemeMode, glass: bool, opacity: f64) {
    set_window_appearance(handle, mode);
    apply_window_material(handle, glass, 0.0);
    set_window_opacity(handle, opacity);
}

pub fn apply_window_material(handle: RawWindowHandle, glass: bool, corner_radius: f64) {
    let Some(hwnd) = hwnd_from_handle(handle) else {
        return;
    };
    unsafe {
        let corner_pref = DWMWCP_ROUND as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&corner_pref as *const u32).cast(),
            size_of::<u32>() as u32,
        );

        let backdrop: u32 = if !glass {
            DWMSBT_NONE as u32
        } else if corner_radius > 0.0 {
            DWMSBT_TRANSIENTWINDOW as u32
        } else {
            DWMSBT_MAINWINDOW as u32
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            (&backdrop as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}

pub fn titlebar_metrics(_handle: RawWindowHandle) -> Option<(f32, f32, f32)> {
    // Windows places window caption buttons on the top-right; no left traffic-light inset.
    Some((0.0, 18.0, 36.0))
}

pub fn set_window_appearance(handle: RawWindowHandle, mode: ThemeMode) {
    let Some(hwnd) = hwnd_from_handle(handle) else {
        return;
    };
    let dark: BOOL = match mode {
        ThemeMode::Dark => TRUE,
        ThemeMode::Light => FALSE,
        ThemeMode::System => {
            if is_windows_apps_dark() {
                TRUE
            } else {
                FALSE
            }
        }
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
    }
}

fn is_windows_apps_dark() -> bool {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = to_wide_null("AppsUseLightTheme");
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut val: u32 = 1;
        let mut size = size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            null_mut(),
            (&mut val as *mut u32).cast(),
            &mut size,
        );
        RegCloseKey(hkey);
        rc == 0 && val == 0
    }
}

pub fn set_window_opacity(handle: RawWindowHandle, alpha: f64) {
    let Some(hwnd) = hwnd_from_handle(handle) else {
        return;
    };
    let clamped = alpha.clamp(0.20, 1.0);
    let byte = (clamped * 255.0).round() as u8;
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if byte < 255 {
            if (ex & WS_EX_LAYERED as isize) == 0 {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
            }
            SetLayeredWindowAttributes(hwnd, 0, byte, LWA_ALPHA);
        } else if (ex & WS_EX_LAYERED as isize) != 0 {
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        }
    }
}

pub fn configure_popover_window(
    handle: RawWindowHandle,
    corner_radius: f64,
    mode: ThemeMode,
    glass: bool,
    opacity: f64,
) {
    set_window_appearance(handle, mode);
    apply_window_material(handle, glass, corner_radius);
    set_window_opacity(handle, opacity);
}

pub fn disable_autofill() {}

pub fn release_memory_pressure() {}

pub fn set_dock_visible(_visible: bool) {}

pub fn set_accessory_activation_policy() {}

const INTERNET_SETTINGS_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

pub fn apply_system_proxy(port: u16, bypass: &[String]) -> Result<(), String> {
    let subkey = to_wide_null(INTERNET_SETTINGS_KEY);
    let mut hkey: HKEY = null_mut();
    unsafe {
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if rc != 0 {
            return Err(format!("打开系统代理注册表失败 (code {rc})"));
        }

        let enable: u32 = 1;
        let server = to_wide_null(&format!("127.0.0.1:{port}"));
        let mut bypass_parts: Vec<&str> = bypass.iter().map(String::as_str).collect();
        if !bypass_parts.iter().any(|s| s.eq_ignore_ascii_case("<local>")) {
            bypass_parts.push("<local>");
        }
        let override_str = to_wide_null(&bypass_parts.join(";"));

        let r1 = RegSetValueExW(
            hkey,
            to_wide_null("ProxyEnable").as_ptr(),
            0,
            REG_DWORD,
            (&enable as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let r2 = RegSetValueExW(
            hkey,
            to_wide_null("ProxyServer").as_ptr(),
            0,
            REG_SZ,
            server.as_ptr().cast(),
            (server.len() * size_of::<u16>()) as u32,
        );
        let r3 = RegSetValueExW(
            hkey,
            to_wide_null("ProxyOverride").as_ptr(),
            0,
            REG_SZ,
            override_str.as_ptr().cast(),
            (override_str.len() * size_of::<u16>()) as u32,
        );
        RegCloseKey(hkey);

        if r1 != 0 || r2 != 0 || r3 != 0 {
            return Err(format!("写入系统代理注册表失败 ({r1}/{r2}/{r3})"));
        }
        notify_internet_settings_changed();
    }
    Ok(())
}

pub fn is_system_proxy_enabled() -> Option<bool> {
    let subkey = to_wide_null(INTERNET_SETTINGS_KEY);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut val: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            to_wide_null("ProxyEnable").as_ptr(),
            null_mut(),
            null_mut(),
            (&mut val as *mut u32).cast(),
            &mut size,
        );
        RegCloseKey(hkey);
        if rc == 0 {
            Some(val != 0)
        } else {
            None
        }
    }
}

pub fn clear_system_proxy() -> Result<(), String> {
    let subkey = to_wide_null(INTERNET_SETTINGS_KEY);
    let mut hkey: HKEY = null_mut();
    unsafe {
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if rc != 0 {
            return Err(format!("打开系统代理注册表失败 (code {rc})"));
        }
        let enable: u32 = 0;
        let r1 = RegSetValueExW(
            hkey,
            to_wide_null("ProxyEnable").as_ptr(),
            0,
            REG_DWORD,
            (&enable as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        RegCloseKey(hkey);
        if r1 != 0 {
            return Err(format!("关闭系统代理注册表失败 (code {r1})"));
        }
        notify_internet_settings_changed();
    }
    Ok(())
}

unsafe fn notify_internet_settings_changed() {
    InternetSetOptionW(null_mut(), INTERNET_OPTION_SETTINGS_CHANGED, null_mut(), 0);
    InternetSetOptionW(null_mut(), INTERNET_OPTION_REFRESH, null_mut(), 0);
}

pub fn extract_app_icon_rgba(app_path: &str, size_px: u32) -> Option<Vec<u8>> {
    if app_path.is_empty() || size_px == 0 || size_px > 512 || !Path::new(app_path).exists() {
        return None;
    }
    unsafe {
        let wide = to_wide_null(app_path);
        let mut sfi: SHFILEINFOW = zeroed();
        let res = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut sfi,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if res == 0 || sfi.hIcon.is_null() {
            return None;
        }
        let rgba = hicon_to_rgba(sfi.hIcon, size_px);
        DestroyIcon(sfi.hIcon);
        rgba
    }
}

pub fn extract_app_icon_png(_app_path: &str, _size_px: u32) -> Option<Vec<u8>> {
    None
}

unsafe fn hicon_to_rgba(hicon: HICON, target_px: u32) -> Option<Vec<u8>> {
    let mut info: ICONINFO = zeroed();
    if GetIconInfo(hicon, &mut info) == 0 {
        return None;
    }
    let color_bmp = info.hbmColor;
    let mask_bmp = info.hbmMask;
    if color_bmp.is_null() {
        if !mask_bmp.is_null() {
            DeleteObject(mask_bmp as _);
        }
        return None;
    }

    let mut bm: BITMAP = zeroed();
    let got_obj = GetObjectW(
        color_bmp as _,
        size_of::<BITMAP>() as i32,
        (&mut bm as *mut BITMAP).cast(),
    );
    if got_obj == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        DeleteObject(color_bmp as _);
        if !mask_bmp.is_null() {
            DeleteObject(mask_bmp as _);
        }
        return None;
    }

    let src_w = bm.bmWidth as u32;
    let src_h = bm.bmHeight as u32;
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: src_w as i32,
            biHeight: -(src_h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        },
        ..zeroed()
    };

    let mut bgra = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
    let screen_dc = GetDC(null_mut());
    let mem_dc = CreateCompatibleDC(screen_dc);
    let lines = GetDIBits(
        mem_dc,
        color_bmp,
        0,
        src_h,
        bgra.as_mut_ptr().cast(),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    DeleteDC(mem_dc);
    ReleaseDC(null_mut(), screen_dc);
    DeleteObject(color_bmp as _);
    if !mask_bmp.is_null() {
        DeleteObject(mask_bmp as _);
    }

    if lines == 0 {
        return None;
    }

    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
    let mut src_rgba = vec![0u8; bgra.len()];
    for (d, s) in src_rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(bgra.as_chunks::<4>().0.iter())
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = if has_alpha { s[3] } else { 255 };
    }

    if src_w == target_px && src_h == target_px {
        Some(src_rgba)
    } else {
        Some(scale_rgba_bilinear(&src_rgba, src_w, src_h, target_px, target_px))
    }
}

fn scale_rgba_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * (sh as f32 / dh as f32) - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;
        for x in 0..dw {
            let fx =
                ((x as f32 + 0.5) * (sw as f32 / dw as f32) - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;

            let i00 = ((y0 * sw + x0) as usize) * 4;
            let i10 = ((y0 * sw + x1) as usize) * 4;
            let i01 = ((y1 * sw + x0) as usize) * 4;
            let i11 = ((y1 * sw + x1) as usize) * 4;
            let o = ((y * dw + x) as usize) * 4;

            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - tx) + src[i10 + c] as f32 * tx;
                let bot = src[i01 + c] as f32 * (1.0 - tx) + src[i11 + c] as f32 * tx;
                out[o + c] = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

pub fn open_path(path: &Path) -> Result<(), String> {
    let op = to_wide_null("open");
    let target = to_wide_null(&path.to_string_lossy());
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
    };
    if rc > 32 {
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
    let op = to_wide_null("open");
    let target = to_wide_null(trimmed);
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
    };
    if rc > 32 {
        Ok(())
    } else {
        Err(format!("无法打开链接 (code {rc})"))
    }
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let wide = to_wide_null(text);
    let bytes = wide.len() * size_of::<u16>();
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return Err(format!("打开剪贴板失败 (code {})", GetLastError()));
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            CloseClipboard();
            return Err("分配剪贴板内存失败".to_string());
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            CloseClipboard();
            return Err("锁定剪贴板内存失败".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), ptr.cast::<u8>(), bytes);
        GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_UNICODETEXT, hmem as HANDLE);
        CloseClipboard();
        if ok.is_null() {
            return Err("写入剪贴板失败".to_string());
        }
    }
    Ok(())
}

pub(crate) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
