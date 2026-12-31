use std::path::Path;
use std::process::Command;

pub const TUN_DAEMON_LABEL: &str = "app.cicada.mihomo";
pub const TUN_PLIST_PATH: &str = "/Library/LaunchDaemons/app.cicada.mihomo.plist";

pub fn tun_service_installed() -> bool {
    Path::new(TUN_PLIST_PATH).is_file()
}

pub fn tun_service_running() -> bool {
    Command::new("launchctl")
        .args(["print", &format!("system/{TUN_DAEMON_LABEL}")])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Installs and bootstraps a minimal privileged LaunchDaemon running Mihomo with TUN capability
/// using macOS's standard administrator prompt via `osascript`. No credentials are stored.
pub fn install_and_start_tun_service(
    mihomo_bin: &Path,
    data_dir: &Path,
    runtime_config: &Path,
) -> Result<(), String> {
    let bin = xml_escape(&mihomo_bin.to_string_lossy());
    let dir = xml_escape(&data_dir.to_string_lossy());
    let cfg = xml_escape(&runtime_config.to_string_lossy());

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{TUN_DAEMON_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{bin}</string>
    <string>-d</string>
    <string>{dir}</string>
    <string>-f</string>
    <string>{cfg}</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>/tmp/cicada-mihomo.log</string>
  <key>StandardErrorPath</key><string>/tmp/cicada-mihomo.err.log</string>
</dict>
</plist>
"#
    );

    let tmp_plist = std::env::temp_dir().join("app.cicada.mihomo.plist");
    std::fs::write(&tmp_plist, plist.as_bytes())
        .map_err(|e| format!("写入临时 LaunchDaemon plist 失败: {e}"))?;

    let tmp_path = shell_quote(&tmp_plist.to_string_lossy());
    let script = format!(
        "do shell script \"install -m 644 -o root -g wheel {tmp_path} {TUN_PLIST_PATH} && \
         (launchctl bootout system/{TUN_DAEMON_LABEL} 2>/dev/null || true) && \
         launchctl bootstrap system {TUN_PLIST_PATH}\" with administrator privileges"
    );

    let out = Command::new("osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("调用管理员授权失败: {e}"))?;
    let _ = std::fs::remove_file(&tmp_plist);

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(format!("安装 TUN 服务失败: {}", stderr.trim()))
    }
}

pub fn uninstall_tun_service() -> Result<(), String> {
    if !tun_service_installed() {
        return Ok(());
    }
    let script = format!(
        "do shell script \"(launchctl bootout system/{TUN_DAEMON_LABEL} 2>/dev/null || true) && \
         rm -f {TUN_PLIST_PATH}\" with administrator privileges"
    );
    let out = Command::new("osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("卸载 TUN 服务失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(format!("卸载 TUN 服务失败: {}", stderr.trim()))
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}
