use std::path::Path;
use std::process::Command;

pub const TUN_SYSTEMD_UNIT: &str = "cicada-mihomo.service";
pub const TUN_UNIT_PATH: &str = "/etc/systemd/system/cicada-mihomo.service";

pub fn tun_service_installed() -> bool {
    Path::new(TUN_UNIT_PATH).is_file()
}

pub fn tun_service_running() -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", TUN_SYSTEMD_UNIT])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Installs and starts `cicada-mihomo.service` using `pkexec` (Polkit graphical prompt),
/// following Clash Verge Rev's Linux Service Mode pattern while keeping the GUI unprivileged.
/// Falls back to direct `setcap` capability grant when systemd is unavailable.
pub fn install_and_start_tun_service(
    mihomo_bin: &Path,
    data_dir: &Path,
    runtime_config: &Path,
) -> Result<(), String> {
    let bin = mihomo_bin.to_string_lossy();
    let dir = data_dir.to_string_lossy();
    let cfg = runtime_config.to_string_lossy();

    let has_systemd = Path::new("/run/systemd/system").is_dir();
    if !has_systemd {
        let cmd = format!(
            "setcap cap_net_admin,cap_net_bind_service=+ep {}",
            shell_quote(&bin)
        );
        return run_pkexec_shell(&cmd, "授予内核 TUN 网络权限失败");
    }

    let unit = format!(
        "[Unit]\n\
         Description=Cicada Mihomo TUN Service\n\
         After=network-online.target\n\
         Wants=network-online.target\n\n\
         [Service]\n\
         Type=simple\n\
         ExecStart={bin} -d {dir} -f {cfg}\n\
         WorkingDirectory={dir}\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         AmbientCapabilities=CAP_NET_ADMIN CAP_NET_BIND_SERVICE\n\
         CapabilityBoundingSet=CAP_NET_ADMIN CAP_NET_BIND_SERVICE\n\
         LimitNOFILE=1048576\n\n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        bin = systemd_quote(&bin),
        dir = systemd_quote(&dir),
        cfg = systemd_quote(&cfg),
    );

    let tmp_unit = std::env::temp_dir().join(TUN_SYSTEMD_UNIT);
    std::fs::write(&tmp_unit, unit.as_bytes())
        .map_err(|e| format!("写入临时 systemd unit 失败: {e}"))?;

    let tmp_q = shell_quote(&tmp_unit.to_string_lossy());
    let script = format!(
        "install -m 644 {tmp_q} {TUN_UNIT_PATH} && \
         systemctl daemon-reload && \
         systemctl enable --now {TUN_SYSTEMD_UNIT} && \
         systemctl restart {TUN_SYSTEMD_UNIT}"
    );
    let res = run_pkexec_shell(&script, "安装并启动 Linux TUN 服务失败");
    let _ = std::fs::remove_file(&tmp_unit);
    res
}

pub fn uninstall_tun_service() -> Result<(), String> {
    if !tun_service_installed() {
        return Ok(());
    }
    let script = format!(
        "(systemctl disable --now {TUN_SYSTEMD_UNIT} 2>/dev/null || true) && \
         rm -f {TUN_UNIT_PATH} && \
         systemctl daemon-reload"
    );
    run_pkexec_shell(&script, "卸载 Linux TUN 服务失败")
}

fn run_pkexec_shell(shell_cmd: &str, err_prefix: &str) -> Result<(), String> {
    let out = Command::new("pkexec")
        .args(["/bin/sh", "-c", shell_cmd])
        .output()
        .map_err(|e| format!("调用 pkexec 授权失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(format!("{err_prefix}: {}", stderr.trim()))
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

fn systemd_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
