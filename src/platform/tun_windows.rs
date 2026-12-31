use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SC_MANAGER_CONNECT, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_SHUTDOWN,
    SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::platform::windows::to_wide_null;

pub const TUN_SERVICE_NAME: &str = "CicadaTunService";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct ServiceRunArgs {
    mihomo_bin: PathBuf,
    data_dir: PathBuf,
    runtime_config: PathBuf,
}

static SERVICE_ARGS: Mutex<Option<ServiceRunArgs>> = Mutex::new(None);
static SERVICE_STATUS_HANDLE_SLOT: Mutex<isize> = Mutex::new(0);
static SERVICE_STOP_EVENT: Mutex<isize> = Mutex::new(0);
static SERVICE_STOPPING: AtomicBool = AtomicBool::new(false);

/// Entry hook called from `main()` when Windows SCM starts `cicada.exe --tun-service <bin> <dir> <cfg>`.
pub fn maybe_run_service_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some("--tun-service") || args.len() < 5 {
        return false;
    }

    if let Ok(mut slot) = SERVICE_ARGS.lock() {
        *slot = Some(ServiceRunArgs {
            mihomo_bin: PathBuf::from(&args[2]),
            data_dir: PathBuf::from(&args[3]),
            runtime_config: PathBuf::from(&args[4]),
        });
    }

    let mut svc_name = to_wide_null(TUN_SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: svc_name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    unsafe {
        StartServiceCtrlDispatcherW(table.as_ptr());
    }
    true
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let svc_name = to_wide_null(TUN_SERVICE_NAME);
    let handle = RegisterServiceCtrlHandlerExW(svc_name.as_ptr(), Some(service_ctrl_handler), null());
    if handle.is_null() {
        return;
    }
    if let Ok(mut slot) = SERVICE_STATUS_HANDLE_SLOT.lock() {
        *slot = handle as isize;
    }
    report_service_status(handle, SERVICE_START_PENDING, 0, 3000);

    let stop_evt = CreateEventW(null(), 1, 0, null());
    if let Ok(mut slot) = SERVICE_STOP_EVENT.lock() {
        *slot = stop_evt as isize;
    }

    let Some(cfg) = SERVICE_ARGS.lock().ok().and_then(|mut g| g.take()) else {
        report_service_status(handle, SERVICE_STOPPED, 1, 0);
        return;
    };

    crate::mihomo::lifecycle::stage_wintun_dll(&cfg.mihomo_bin, &cfg.data_dir);
    let mut child: Option<Child> = spawn_mihomo_for_service(&cfg);
    if child.is_none() {
        report_service_status(handle, SERVICE_STOPPED, 2, 0);
        return;
    }

    report_service_status(handle, SERVICE_RUNNING, 0, 0);

    while !SERVICE_STOPPING.load(Ordering::Acquire) {
        if !stop_evt.is_null() && WaitForSingleObject(stop_evt, 500) == WAIT_OBJECT_0 {
            break;
        }
        if let Some(ref mut ch) = child {
            if let Ok(Some(_)) = ch.try_wait() {
                if !SERVICE_STOPPING.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(500));
                    child = spawn_mihomo_for_service(&cfg);
                }
            }
        }
    }

    report_service_status(handle, SERVICE_STOP_PENDING, 0, 3000);
    if let Some(mut ch) = child {
        let _ = ch.kill();
        let _ = ch.wait();
    }
    if !stop_evt.is_null() {
        CloseHandle(stop_evt);
    }
    report_service_status(handle, SERVICE_STOPPED, 0, 0);
}

fn spawn_mihomo_for_service(cfg: &ServiceRunArgs) -> Option<Child> {
    Command::new(&cfg.mihomo_bin)
        .arg("-d")
        .arg(&cfg.data_dir)
        .arg("-f")
        .arg(&cfg.runtime_config)
        .current_dir(&cfg.data_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            SERVICE_STOPPING.store(true, Ordering::Release);
            if let Ok(slot) = SERVICE_STATUS_HANDLE_SLOT.lock() {
                if *slot != 0 {
                    report_service_status(*slot as SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING, 0, 3000);
                }
            }
            if let Ok(slot) = SERVICE_STOP_EVENT.lock() {
                if *slot != 0 {
                    SetEvent(*slot as _);
                }
            }
            0
        }
        _ => 0,
    }
}

unsafe fn report_service_status(
    handle: SERVICE_STATUS_HANDLE,
    state: u32,
    exit_code: u32,
    wait_hint: u32,
) {
    let controls_accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: controls_accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint,
    };
    SetServiceStatus(handle, &status);
}

pub fn tun_service_installed() -> bool {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return false;
        }
        let name = to_wide_null(TUN_SERVICE_NAME);
        let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
        let exists = !svc.is_null();
        if exists {
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        exists
    }
}

pub fn tun_service_running() -> bool {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return false;
        }
        let name = to_wide_null(TUN_SERVICE_NAME);
        let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
        if svc.is_null() {
            CloseServiceHandle(scm);
            return false;
        }
        let mut status: SERVICE_STATUS = zeroed();
        let ok = QueryServiceStatus(svc, &mut status) != 0 && status.dwCurrentState == SERVICE_RUNNING;
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        ok
    }
}

/// Installs and starts `CicadaTunService` via a single UAC prompt (`ShellExecuteExW("runas")`).
/// The service runs `cicada.exe --tun-service <mihomo.exe> <data_dir> <runtime.yaml>` as LocalSystem,
/// matching Clash Verge's Windows Service Mode architecture with zero extra helper binaries.
pub fn install_and_start_tun_service(
    mihomo_bin: &Path,
    data_dir: &Path,
    runtime_config: &Path,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取 Cicada 路径: {e}"))?;
    crate::mihomo::lifecycle::stage_wintun_dll(mihomo_bin, data_dir);

    let bin_path_cmd = format!(
        "\"{}\" --tun-service \"{}\" \"{}\" \"{}\"",
        exe.display(),
        mihomo_bin.display(),
        data_dir.display(),
        runtime_config.display()
    );
    let ps_script = format!(
        "$ErrorActionPreference='Stop';\
         sc.exe stop {svc} 2>$null | Out-Null;\
         Start-Sleep -Milliseconds 300;\
         sc.exe delete {svc} 2>$null | Out-Null;\
         Start-Sleep -Milliseconds 300;\
         New-Service -Name '{svc}' -DisplayName 'Cicada TUN Service' -BinaryPathName '{bin}' -StartupType Automatic | Out-Null;\
         Start-Service -Name '{svc}'",
        svc = TUN_SERVICE_NAME,
        bin = bin_path_cmd.replace('\'', "''"),
    );

    run_elevated_powershell(&ps_script)?;
    for _ in 0..20 {
        if tun_service_running() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err("Windows TUN 服务已安装但未在预期时间内启动".to_string())
}

pub fn uninstall_tun_service() -> Result<(), String> {
    if !tun_service_installed() {
        return Ok(());
    }
    let ps_script = format!(
        "sc.exe stop {svc} 2>$null | Out-Null;\
         Start-Sleep -Milliseconds 300;\
         sc.exe delete {svc} 2>$null | Out-Null",
        svc = TUN_SERVICE_NAME,
    );
    run_elevated_powershell(&ps_script)
}

fn run_elevated_powershell(script: &str) -> Result<(), String> {
    let file = to_wide_null("powershell.exe");
    let verb = to_wide_null("runas");
    let params = to_wide_null(&format!(
        "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -Command \"{}\"",
        script.replace('"', "\\\"")
    ));

    unsafe {
        let mut sei: SHELLEXECUTEINFOW = zeroed();
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.lpParameters = params.as_ptr();
        sei.nShow = SW_HIDE;

        if ShellExecuteExW(&mut sei) == 0 {
            return Err("用户取消了管理员授权或无法提权执行".to_string());
        }
        if !sei.hProcess.is_null() {
            WaitForSingleObject(sei.hProcess, INFINITE);
            CloseHandle(sei.hProcess);
        }
    }
    Ok(())
}
