use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::contracts::{
    KernelState, CICADA_SOCKET_PATH, CICADA_WIN_CONTROLLER_HOST, CICADA_WIN_CONTROLLER_PORT,
};
use crate::mihomo::api::MihomoApi;
use crate::mihomo::transport::ControllerEndpoint;
use crate::storage::AppSettings;

pub struct ManagedChild {
    child: Child,
}

impl ManagedChild {
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct DetectedKernel {
    pub endpoint: ControllerEndpoint,
    pub state: KernelState,
    pub child: Option<ManagedChild>,
}

/// Probes candidate Mihomo endpoints in priority order so Cicada never collides with
/// an already-running Clash Verge / Mihomo instance.
pub fn probe_external_endpoints(settings: &AppSettings) -> Option<(ControllerEndpoint, String)> {
    let mut candidates: Vec<ControllerEndpoint> = Vec::new();

    if let Some(ref raw) = settings.external_controller_override {
        let secret = settings.external_secret_override.as_deref().unwrap_or("");
        if let Some(ep) = ControllerEndpoint::parse_override(raw, secret) {
            candidates.push(ep);
        }
    }

    #[cfg(unix)]
    {
        let uid = unsafe { libc::geteuid() };
        let unix_candidates = [
            format!("/var/run/clash-verge-service/users/{uid}/verge-mihomo.sock"),
            format!("/run/clash-verge-service/users/{uid}/verge-mihomo.sock"),
            "/var/run/clash-verge-service/verge-mihomo.sock".to_string(),
            "/run/clash-verge-service/verge-mihomo.sock".to_string(),
            "/tmp/verge/verge-mihomo.sock".to_string(),
            "/tmp/verge-mihomo.sock".to_string(),
            "/tmp/mihomo.sock".to_string(),
        ];
        for path in unix_candidates {
            let p = PathBuf::from(path);
            if p.exists() {
                candidates.push(ControllerEndpoint::UnixSocket {
                    path: p,
                    secret: String::new(),
                });
            }
        }
    }

    candidates.push(ControllerEndpoint::Http {
        host: "127.0.0.1".to_string(),
        port: 9090,
        secret: settings
            .external_secret_override
            .clone()
            .unwrap_or_default(),
    });
    candidates.push(ControllerEndpoint::Http {
        host: "127.0.0.1".to_string(),
        port: 9097,
        secret: settings
            .external_secret_override
            .clone()
            .unwrap_or_default(),
    });

    for ep in candidates {
        let api = MihomoApi::new(ep.clone());
        if let Ok(version) = api.version() {
            return Some((ep, version));
        }
    }
    None
}

pub fn probe_cicada_socket() -> Option<(ControllerEndpoint, String)> {
    #[cfg(unix)]
    {
        let sock = PathBuf::from(CICADA_SOCKET_PATH);
        if sock.exists() {
            let ep = ControllerEndpoint::UnixSocket {
                path: sock,
                secret: String::new(),
            };
            if let Ok(ver) = MihomoApi::new(ep.clone()).version() {
                return Some((ep, ver));
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if crate::platform::tun_service_running() {
            let ep = ControllerEndpoint::Http {
                host: CICADA_WIN_CONTROLLER_HOST.to_string(),
                port: CICADA_WIN_CONTROLLER_PORT,
                secret: String::new(),
            };
            if let Ok(ver) = MihomoApi::new(ep.clone()).version() {
                return Some((ep, ver));
            }
        }
    }
    let _ = (CICADA_WIN_CONTROLLER_HOST, CICADA_WIN_CONTROLLER_PORT, CICADA_SOCKET_PATH);
    None
}

/// Polls Cicada's managed controller socket until it responds (reusing `start_sidecar`'s budget).
pub fn wait_for_cicada_socket() -> bool {
    for _ in 0..25 {
        if probe_cicada_socket().is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

pub fn find_mihomo_binary(data_dir: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                for rel in ["bin\\mihomo.exe", "mihomo.exe"] {
                    let candidate = exe_dir.join(rel);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
        let local_bin = data_dir.join("bin").join("mihomo.exe");
        if local_bin.is_file() {
            return Some(local_bin);
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join("mihomo.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                for rel in [
                    "../Resources/bin/mihomo",
                    "bin/mihomo",
                    "mihomo",
                    "../lib/cicada/mihomo",
                ] {
                    let bundled = exe_dir.join(rel);
                    if bundled.is_file() {
                        return Some(bundled);
                    }
                }
            }
        }
        let local_bin = data_dir.join("bin").join("mihomo");
        if local_bin.is_file() {
            return Some(local_bin);
        }
        for candidate in [
            "/usr/lib/cicada/mihomo",
            "/opt/homebrew/bin/mihomo",
            "/usr/local/bin/mihomo",
            "/usr/bin/mihomo",
        ] {
            let p = Path::new(candidate);
            if p.is_file() {
                return Some(p.to_path_buf());
            }
        }
        None
    }
}

/// Ensures bundled `wintun.dll` next to `mihomo.exe` is staged into `data_dir` on Windows
/// so Mihomo's TUN driver always locates it cleanly.
#[cfg(target_os = "windows")]
pub fn stage_wintun_dll(mihomo_bin: &Path, data_dir: &Path) {
    if let Some(bin_dir) = mihomo_bin.parent() {
        let src = bin_dir.join("wintun.dll");
        if src.is_file() {
            let dst = data_dir.join("wintun.dll");
            let need_copy = match (std::fs::metadata(&src), std::fs::metadata(&dst)) {
                (Ok(sm), Ok(dm)) => sm.len() != dm.len(),
                (Ok(_), Err(_)) => true,
                _ => false,
            };
            if need_copy {
                let _ = std::fs::copy(&src, &dst);
            }
        }
    }
}

pub fn start_sidecar(
    mihomo_bin: &Path,
    data_dir: &Path,
    runtime_config: &Path,
) -> Result<(ControllerEndpoint, String, ManagedChild), String> {
    #[cfg(unix)]
    let _ = std::fs::remove_file(CICADA_SOCKET_PATH);

    #[cfg(target_os = "windows")]
    stage_wintun_dll(mihomo_bin, data_dir);

    let mut cmd = Command::new(mihomo_bin);
    cmd.arg("-d")
        .arg(data_dir)
        .arg("-f")
        .arg(runtime_config)
        .current_dir(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 Mihomo 失败 ({}): {e}", mihomo_bin.display()))?;

    let mut managed = ManagedChild { child };

    #[cfg(unix)]
    let ep = ControllerEndpoint::UnixSocket {
        path: PathBuf::from(CICADA_SOCKET_PATH),
        secret: String::new(),
    };
    #[cfg(not(unix))]
    let ep = ControllerEndpoint::Http {
        host: CICADA_WIN_CONTROLLER_HOST.to_string(),
        port: CICADA_WIN_CONTROLLER_PORT,
        secret: String::new(),
    };

    for _ in 0..25 {
        if let Ok(ver) = MihomoApi::new(ep.clone()).version() {
            return Ok((ep, ver, managed));
        }
        thread::sleep(Duration::from_millis(100));
    }

    managed.stop();
    Err("Mihomo 启动超时，未响应控制接口".to_string())
}

/// Startup auto-detection:
/// 1. Reuse running Cicada daemon socket (e.g. privileged TUN service).
/// 2. Gently attach to any already-running external Mihomo (Clash Verge) without port collision.
/// 3. Otherwise lazily build/resolve `runtime.yaml` and spawn managed sidecar.
pub fn detect_or_start_kernel_lazy<F>(
    data_dir: &Path,
    settings: &AppSettings,
    resolve_runtime_config: F,
) -> Option<DetectedKernel>
where
    F: FnOnce() -> PathBuf,
{
    if let Some((ep, ver)) = probe_cicada_socket() {
        let is_tun = crate::platform::tun_service_running();
        let state = if is_tun {
            KernelState::ManagedTunService { version: ver }
        } else {
            KernelState::ManagedSidecar { version: ver }
        };
        return Some(DetectedKernel {
            endpoint: ep,
            state,
            child: None,
        });
    }

    if let Some((ep, ver)) = probe_external_endpoints(settings) {
        let label = ep.display_label();
        return Some(DetectedKernel {
            endpoint: ep,
            state: KernelState::External {
                label,
                version: ver,
            },
            child: None,
        });
    }

    if let Some(bin) = find_mihomo_binary(data_dir) {
        let runtime_config = resolve_runtime_config();
        if runtime_config.is_file() {
            if let Ok((ep, ver, child)) = start_sidecar(&bin, data_dir, &runtime_config) {
                return Some(DetectedKernel {
                    endpoint: ep,
                    state: KernelState::ManagedSidecar { version: ver },
                    child: Some(child),
                });
            }
        }
    }

    None
}

pub fn detect_or_start_kernel(
    data_dir: &Path,
    runtime_config: &Path,
    settings: &AppSettings,
) -> Option<DetectedKernel> {
    detect_or_start_kernel_lazy(data_dir, settings, || runtime_config.to_path_buf())
}
