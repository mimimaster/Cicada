use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::storage::settings::ensure_private_dir;

pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/mimimaster/Cicada/releases/latest";
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/mimimaster/Cicada/releases";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const UPDATE_CHECK_STARTUP_DELAY_SECS: u64 = 5;
pub const UPDATE_CHECK_TIMEOUT_SECS: u64 = 10;
pub const UPDATE_DOWNLOAD_READ_TIMEOUT_SECS: u64 = 30;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const UPDATER_WAIT_ATTEMPTS: u32 = 30;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_REPORT_INTERVAL_MS: u64 = 100;

#[derive(Debug, Clone)]
pub struct UpdateAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateRelease {
    pub version: String,
    pub tag_name: String,
    pub title: String,
    pub notes: String,
    pub html_url: String,
    pub published_at: Option<String>,
    pub asset: Option<UpdateAsset>,
}

#[derive(Debug, Clone)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String, latest: String },
    Available(UpdateRelease),
}

#[derive(Debug, Clone)]
pub struct PreparedUpdate {
    pub version: String,
    pub asset_name: String,
    pub package_path: PathBuf,
    pub updates_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub enum InstallOutcome {
    Restarting,
    OpenedInstaller(String),
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseResp {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAssetResp>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubAssetResp {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub fn normalize_version(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['v', 'V'])
        .trim()
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

impl ParsedSemVer {
    fn parse(raw: &str) -> Option<Self> {
        let norm = normalize_version(raw);
        let without_build = norm.split('+').next()?.trim();
        let (core, prerelease) = match without_build.split_once('-') {
            Some((c, pre)) if !pre.is_empty() => (c, Some(pre.to_string())),
            Some((c, _)) => (c, None),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for ParsedSemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for ParsedSemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_it = a.split('.');
    let mut b_it = b.split('.');
    loop {
        match (a_it.next(), b_it.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ai), Some(bi)) => {
                let ord = match (ai.parse::<u64>(), bi.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ai.cmp(bi),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (ParsedSemVer::parse(latest), ParsedSemVer::parse(current)) {
        (Some(l), Some(c)) => l > c,
        _ => {
            let l = normalize_version(latest);
            let c = normalize_version(current);
            !l.is_empty() && l != c
        }
    }
}

fn user_agent() -> String {
    format!("Cicada/{CURRENT_VERSION}")
}

fn build_agent(read_timeout: Duration, proxy_port: Option<u16>) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(UPDATE_CHECK_TIMEOUT_SECS))
        .timeout_read(read_timeout);
    if let Some(port) = proxy_port {
        let proxy = ureq::Proxy::new(format!("http://127.0.0.1:{port}"))
            .map_err(|e| format!("构造本地代理失败: {e}"))?;
        builder = builder.proxy(proxy);
    }
    Ok(builder.build())
}

fn http_get(
    url: &str,
    accept_github_json: bool,
    read_timeout: Duration,
    proxy_port: Option<u16>,
) -> Result<ureq::Response, String> {
    let send = |proxy: Option<u16>| -> Result<ureq::Response, ureq::Error> {
        let agent = match build_agent(read_timeout, proxy) {
            Ok(a) => a,
            Err(_) => ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(UPDATE_CHECK_TIMEOUT_SECS))
                .timeout_read(read_timeout)
                .build(),
        };
        let mut req = agent.get(url).set("User-Agent", &user_agent());
        if accept_github_json {
            req = req
                .set("Accept", "application/vnd.github+json")
                .set("X-GitHub-Api-Version", "2022-11-28");
        }
        req.call()
    };

    match send(None) {
        Ok(resp) => Ok(resp),
        Err(ureq::Error::Transport(first_err)) => {
            if let Some(port) = proxy_port {
                match send(Some(port)) {
                    Ok(resp) => Ok(resp),
                    Err(ureq::Error::Status(code, _)) => Err(map_http_status(code)),
                    Err(ureq::Error::Transport(proxy_err)) => {
                        Err(format!("网络请求失败: {proxy_err}（直连失败: {first_err}）"))
                    }
                }
            } else {
                Err(format!("网络请求失败: {first_err}"))
            }
        }
        Err(ureq::Error::Status(code, _)) => Err(map_http_status(code)),
    }
}

fn map_http_status(code: u16) -> String {
    match code {
        403 | 429 => "GitHub API 访问频率受限，请稍后重试".to_string(),
        404 => "未找到已发布的版本信息".to_string(),
        _ => format!("更新服务器返回错误状态 HTTP {code}"),
    }
}

pub fn check_latest_release(proxy_port: Option<u16>) -> Result<UpdateCheckOutcome, String> {
    let resp = http_get(
        GITHUB_LATEST_RELEASE_API,
        true,
        Duration::from_secs(UPDATE_CHECK_TIMEOUT_SECS),
        proxy_port,
    )?;
    let raw = resp
        .into_string()
        .map_err(|e| format!("读取更新信息失败: {e}"))?;
    let gh: GitHubReleaseResp =
        serde_json::from_str(&raw).map_err(|e| format!("解析更新信息失败: {e}"))?;

    if gh.draft || gh.prerelease {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: CURRENT_VERSION.to_string(),
            latest: CURRENT_VERSION.to_string(),
        });
    }

    let latest_version = normalize_version(&gh.tag_name);
    if !is_newer_version(&latest_version, CURRENT_VERSION) {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: CURRENT_VERSION.to_string(),
            latest: latest_version,
        });
    }

    let prefer_deb = is_linux_deb_install();
    let asset = select_asset_for(
        &gh.assets,
        std::env::consts::OS,
        std::env::consts::ARCH,
        prefer_deb,
    );
    let title = gh
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&gh.tag_name)
        .to_string();
    let notes = gh.body.unwrap_or_default().trim().to_string();
    let html_url = gh
        .html_url
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .unwrap_or_else(|| GITHUB_RELEASES_PAGE.to_string());

    Ok(UpdateCheckOutcome::Available(UpdateRelease {
        version: latest_version,
        tag_name: gh.tag_name,
        title,
        notes,
        html_url,
        published_at: gh.published_at,
        asset,
    }))
}

fn is_linux_deb_install() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::current_exe()
            .ok()
            .is_some_and(|p| p == Path::new("/usr/bin/cicada"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn select_asset_for(
    assets: &[GitHubAssetResp],
    os: &str,
    arch: &str,
    prefer_deb: bool,
) -> Option<UpdateAsset> {
    let pick = match (os, arch) {
        ("windows", "x86_64") => find_asset(assets, |n| {
            n.ends_with(".zip") && n.contains("windows") && (n.contains("x64") || n.contains("amd64"))
        }),
        ("windows", "aarch64") => find_asset(assets, |n| {
            n.ends_with(".zip")
                && n.contains("windows")
                && (n.contains("arm64") || n.contains("aarch64"))
        }),
        ("macos", "aarch64") => find_asset(assets, |n| {
            n.ends_with(".dmg") && (n.contains("arm64") || n.contains("aarch64"))
        })
        .or_else(|| find_asset(assets, |n| n.ends_with(".dmg") && n.contains("universal"))),
        ("macos", "x86_64") => find_asset(assets, |n| {
            n.ends_with(".dmg") && (n.contains("x86_64") || n.contains("x64") || n.contains("amd64"))
        })
        .or_else(|| find_asset(assets, |n| n.ends_with(".dmg") && n.contains("universal"))),
        ("linux", "x86_64") => {
            let deb = || {
                find_asset(assets, |n| {
                    n.ends_with(".deb") && (n.contains("amd64") || n.contains("x86_64"))
                })
            };
            let tar = || {
                find_asset(assets, |n| {
                    n.ends_with(".tar.gz")
                        && n.contains("linux")
                        && (n.contains("amd64") || n.contains("x86_64"))
                })
            };
            if prefer_deb {
                deb().or_else(tar)
            } else {
                tar().or_else(deb)
            }
        }
        ("linux", "aarch64") => {
            let deb = || {
                find_asset(assets, |n| {
                    n.ends_with(".deb") && (n.contains("arm64") || n.contains("aarch64"))
                })
            };
            let tar = || {
                find_asset(assets, |n| {
                    n.ends_with(".tar.gz")
                        && n.contains("linux")
                        && (n.contains("arm64") || n.contains("aarch64"))
                })
            };
            if prefer_deb {
                deb().or_else(tar)
            } else {
                tar().or_else(deb)
            }
        }
        _ => None,
    }?;

    let exact_sha_name = format!("{}.sha256", pick.name).to_ascii_lowercase();
    let sha256_url = assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase() == exact_sha_name)
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        })
        .map(|a| a.browser_download_url.clone());

    Some(UpdateAsset {
        name: pick.name.clone(),
        download_url: pick.browser_download_url.clone(),
        size: pick.size,
        sha256_url,
    })
}

fn find_asset<'a>(
    assets: &'a [GitHubAssetResp],
    pred: impl Fn(&str) -> bool,
) -> Option<&'a GitHubAssetResp> {
    assets
        .iter()
        .find(|a| pred(&a.name.to_ascii_lowercase()))
}

pub fn parse_sha256_for_asset(content: &str, asset_name: &str) -> Option<String> {
    let mut fallback_single: Option<String> = None;
    let mut valid_line_count = 0usize;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        if !is_valid_sha256_hex(hash) {
            continue;
        }
        valid_line_count += 1;
        let hash_lower = hash.to_ascii_lowercase();
        if let Some(file_part) = parts.next() {
            let clean = file_part.trim_start_matches('*');
            let base = Path::new(clean)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(clean);
            if base.eq_ignore_ascii_case(asset_name) {
                return Some(hash_lower);
            }
        }
        if fallback_single.is_none() {
            fallback_single = Some(hash_lower);
        }
    }

    if valid_line_count == 1 {
        fallback_single
    } else {
        None
    }
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sanitize_asset_filename(name: &str) -> Result<String, String> {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if base.is_empty() || base == "." || base == ".." || base.contains(['/', '\\']) {
        return Err(format!("非法安装包文件名: {name}"));
    }
    Ok(base.to_string())
}

pub fn download_and_prepare_update(
    release: &UpdateRelease,
    data_dir: &Path,
    proxy_port: Option<u16>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PreparedUpdate, String> {
    let asset = release
        .asset
        .as_ref()
        .ok_or_else(|| "当前平台暂无可自动安装的更新包，请前往发布页下载".to_string())?;
    let safe_name = sanitize_asset_filename(&asset.name)?;
    let updates_dir = data_dir.join("updates");
    ensure_private_dir(&updates_dir)?;

    let part_path = updates_dir.join(format!("{safe_name}.part"));
    let final_path = updates_dir.join(&safe_name);
    let _ = fs::remove_file(&part_path);

    let resp = http_get(
        &asset.download_url,
        false,
        Duration::from_secs(UPDATE_DOWNLOAD_READ_TIMEOUT_SECS),
        proxy_port,
    )?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(asset.size);

    on_progress(0, total_bytes);

    let mut reader = resp.into_reader();
    let mut file = File::create(&part_path).map_err(|e| format!("创建临时安装包失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut downloaded: u64 = 0;
    let mut last_report = Instant::now();

    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("下载安装包中断: {e}")
        })?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("写入安装包失败: {e}")
        })?;
        hasher.update(&buf[..n]);
        downloaded = downloaded.saturating_add(n as u64);
        if last_report.elapsed() >= Duration::from_millis(PROGRESS_REPORT_INTERVAL_MS) {
            on_progress(downloaded, total_bytes.max(downloaded));
            last_report = Instant::now();
        }
    }
    file.flush().map_err(|e| format!("刷新安装包文件失败: {e}"))?;
    drop(file);
    on_progress(downloaded, total_bytes.max(downloaded));

    if downloaded == 0 {
        let _ = fs::remove_file(&part_path);
        return Err("下载的安装包为空，请重试".to_string());
    }

    if let Some(ref sha_url) = asset.sha256_url {
        let sha_resp = http_get(
            sha_url,
            false,
            Duration::from_secs(UPDATE_CHECK_TIMEOUT_SECS),
            proxy_port,
        )
        .map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("获取 SHA-256 校验文件失败: {e}")
        })?;
        let sha_text = sha_resp.into_string().map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("读取 SHA-256 校验文件失败: {e}")
        })?;
        let expected = parse_sha256_for_asset(&sha_text, &safe_name).ok_or_else(|| {
            let _ = fs::remove_file(&part_path);
            "校验文件中未找到对应安装包的 SHA-256 摘要".to_string()
        })?;
        let actual = hex_lower(&hasher.finalize());
        if actual != expected {
            let _ = fs::remove_file(&part_path);
            return Err("安装包 SHA-256 校验不匹配，已中止安装".to_string());
        }
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| format!("保存安装包失败: {e}"))?;

    Ok(PreparedUpdate {
        version: release.version.clone(),
        asset_name: safe_name,
        package_path: final_path,
        updates_dir,
    })
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn sanitize_path_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "latest".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".cicada-write-test-{}", std::process::id()));
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn apply_prepared_update(prepared: &PreparedUpdate) -> Result<InstallOutcome, String> {
    #[cfg(target_os = "windows")]
    {
        apply_windows_update(prepared)
    }
    #[cfg(target_os = "macos")]
    {
        apply_macos_update(prepared)
    }
    #[cfg(target_os = "linux")]
    {
        apply_linux_update(prepared)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = prepared;
        Err("当前平台暂不支持应用内自动安装，请前往发布页手动更新".to_string())
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_update(prepared: &PreparedUpdate) -> Result<InstallOutcome, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| "无法定位当前程序目录".to_string())?;

    let stage_dir = prepared
        .updates_dir
        .join(format!("stage-{}", sanitize_path_segment(&prepared.version)));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("创建临时解压目录失败: {e}"))?;

    let expand_cmd = format!(
        "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
        ps_single_quote(&prepared.package_path.to_string_lossy()),
        ps_single_quote(&stage_dir.to_string_lossy()),
    );
    let expand_out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &expand_cmd,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("调用 PowerShell 解压失败: {e}"))?;
    if !expand_out.status.success() {
        let stderr = String::from_utf8_lossy(&expand_out.stderr);
        return Err(format!("解压安装包失败: {}", stderr.trim()));
    }

    let source_dir = find_dir_containing(&stage_dir, "cicada.exe")
        .ok_or_else(|| "安装包中未找到 cicada.exe".to_string())?;

    let script_path = prepared.updates_dir.join("apply-update.ps1");
    let pid = std::process::id();
    let script = format!(
        "\u{FEFF}$ErrorActionPreference = 'Stop'\r\n\
$oldPid = {pid}\r\n\
for ($i = 0; $i -lt {attempts}; $i++) {{\r\n\
    if (-not (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) {{ break }}\r\n\
    Start-Sleep -Milliseconds 500\r\n\
}}\r\n\
$src = {src}\r\n\
$dst = {dst}\r\n\
$stage = {stage}\r\n\
$pkg = {pkg}\r\n\
$exe = {exe}\r\n\
$copied = $false\r\n\
for ($try = 0; $try -lt 6; $try++) {{\r\n\
    try {{\r\n\
        Copy-Item -LiteralPath (Join-Path $src 'cicada.exe') -Destination $exe -Force\r\n\
        $copied = $true\r\n\
        break\r\n\
    }} catch {{\r\n\
        Start-Sleep -Milliseconds 500\r\n\
    }}\r\n\
}}\r\n\
if ($copied) {{\r\n\
    Get-ChildItem -LiteralPath $src | Where-Object {{ $_.Name -ne 'cicada.exe' }} | ForEach-Object {{\r\n\
        Copy-Item -LiteralPath $_.FullName -Destination $dst -Recurse -Force -ErrorAction SilentlyContinue\r\n\
    }}\r\n\
    Start-Process -FilePath $exe\r\n\
}}\r\n\
Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue\r\n\
Remove-Item -LiteralPath $pkg -Force -ErrorAction SilentlyContinue\r\n\
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue\r\n",
        pid = pid,
        attempts = UPDATER_WAIT_ATTEMPTS,
        src = ps_single_quote(&source_dir.to_string_lossy()),
        dst = ps_single_quote(&install_dir.to_string_lossy()),
        stage = ps_single_quote(&stage_dir.to_string_lossy()),
        pkg = ps_single_quote(&prepared.package_path.to_string_lossy()),
        exe = ps_single_quote(&current_exe.to_string_lossy()),
    );
    fs::write(&script_path, script.as_bytes()).map_err(|e| format!("写入更新脚本失败: {e}"))?;

    if dir_is_writable(install_dir) {
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .spawn()
            .map_err(|e| format!("启动更新脚本失败: {e}"))?;
    } else {
        let verb: Vec<u16> = "runas\0".encode_utf16().collect();
        let file: Vec<u16> = "powershell.exe\0".encode_utf16().collect();
        let params_str = format!(
            "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{}\"",
            script_path.to_string_lossy().replace('"', "\\\"")
        );
        let params: Vec<u16> = params_str
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let rc = unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                null(),
                SW_HIDE,
            ) as isize
        };
        if rc <= 32 {
            return Err("请求管理员权限失败或已取消".to_string());
        }
    }

    Ok(InstallOutcome::Restarting)
}

#[cfg(target_os = "windows")]
fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn find_dir_containing(root: &Path, filename: &str) -> Option<PathBuf> {
    if root.join(filename).is_file() {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_dir_containing(&path, filename) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn find_macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|s| s.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|s| s.to_str()) != Some("Contents") {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension().and_then(|s| s.to_str()) == Some("app") {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn apply_macos_update(prepared: &PreparedUpdate) -> Result<InstallOutcome, String> {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let Some(target_app) = find_macos_app_bundle(&current_exe) else {
        crate::platform::open_path(&prepared.package_path)?;
        return Ok(InstallOutcome::OpenedInstaller(
            "当前为开发态运行，已下载并打开 DMG 安装包".to_string(),
        ));
    };

    let mount_dir = prepared
        .updates_dir
        .join(format!("mnt-{}", sanitize_path_segment(&prepared.version)));
    let _ = Command::new("hdiutil")
        .args(["detach", "-force", "-quiet"])
        .arg(&mount_dir)
        .status();
    let _ = fs::remove_dir_all(&mount_dir);
    fs::create_dir_all(&mount_dir).map_err(|e| format!("创建临时挂载点失败: {e}"))?;

    let attach = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount_dir)
        .arg(&prepared.package_path)
        .output()
        .map_err(|e| format!("挂载 DMG 失败: {e}"))?;
    if !attach.status.success() {
        let stderr = String::from_utf8_lossy(&attach.stderr);
        let _ = fs::remove_dir_all(&mount_dir);
        return Err(format!("挂载 DMG 失败: {}", stderr.trim()));
    }

    let src_app = find_macos_app_in_dir(&mount_dir).ok_or_else(|| {
        let _ = Command::new("hdiutil")
            .args(["detach", "-force", "-quiet"])
            .arg(&mount_dir)
            .status();
        "DMG 中未找到 Cicada.app".to_string()
    })?;

    let parent_writable = target_app.parent().is_some_and(dir_is_writable);
    let script_path = prepared.updates_dir.join("apply-update.sh");
    let pid = std::process::id();

    let swap_block = if parent_writable {
        format!(
            "SWAP_OK=0\n\
BACKUP={bak}\n\
rm -rf \"$BACKUP\"\n\
if mv {dst} \"$BACKUP\"; then\n\
  if ditto {src} {dst}; then\n\
    rm -rf \"$BACKUP\"\n\
    SWAP_OK=1\n\
  else\n\
    mv \"$BACKUP\" {dst} >/dev/null 2>&1 || true\n\
  fi\n\
fi\n",
            src = sh_single_quote(&src_app.to_string_lossy()),
            dst = sh_single_quote(&target_app.to_string_lossy()),
            bak = sh_single_quote(&format!("{}.old", target_app.to_string_lossy())),
        )
    } else {
        let inner = format!(
            "rm -rf {bak} && mv {dst} {bak} && (ditto {src} {dst} && rm -rf {bak} || (mv {bak} {dst}; exit 1))",
            src = sh_single_quote(&src_app.to_string_lossy()),
            dst = sh_single_quote(&target_app.to_string_lossy()),
            bak = sh_single_quote(&format!("{}.old", target_app.to_string_lossy())),
        );
        let osa = format!(
            "do shell script \"{}\" with administrator privileges",
            inner.replace('\\', "\\\\").replace('"', "\\\"")
        );
        format!(
            "SWAP_OK=0\n\
if osascript -e {osa}; then\n\
  SWAP_OK=1\n\
fi\n",
            osa = sh_single_quote(&osa),
        )
    };

    let script = format!(
        "#!/bin/sh\n\
set -u\n\
OLD_PID={pid}\n\
i=0\n\
while [ $i -lt {attempts} ]; do\n\
  if ! kill -0 \"$OLD_PID\" 2>/dev/null; then\n\
    break\n\
  fi\n\
  sleep 0.5\n\
  i=$((i + 1))\n\
done\n\
{swap_block}\
hdiutil detach {mnt} -quiet >/dev/null 2>&1 || hdiutil detach {mnt} -force -quiet >/dev/null 2>&1 || true\n\
rmdir {mnt} >/dev/null 2>&1 || true\n\
if [ \"$SWAP_OK\" -eq 1 ]; then\n\
  rm -f {pkg}\n\
  open -n {dst}\n\
fi\n\
rm -f {self_script}\n",
        pid = pid,
        attempts = UPDATER_WAIT_ATTEMPTS,
        swap_block = swap_block,
        mnt = sh_single_quote(&mount_dir.to_string_lossy()),
        pkg = sh_single_quote(&prepared.package_path.to_string_lossy()),
        dst = sh_single_quote(&target_app.to_string_lossy()),
        self_script = sh_single_quote(&script_path.to_string_lossy()),
    );

    fs::write(&script_path, script.as_bytes()).map_err(|e| format!("写入更新脚本失败: {e}"))?;
    let _ = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700));

    Command::new("/bin/sh")
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动更新脚本失败: {e}"))?;

    Ok(InstallOutcome::Restarting)
}

#[cfg(target_os = "macos")]
fn find_macos_app_in_dir(dir: &Path) -> Option<PathBuf> {
    let preferred = dir.join("Cicada.app");
    if preferred.is_dir() {
        return Some(preferred);
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() && path.extension().and_then(|s| s.to_str()) == Some("app") {
            return Some(path);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn apply_linux_update(prepared: &PreparedUpdate) -> Result<InstallOutcome, String> {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let script_path = prepared.updates_dir.join("apply-update.sh");
    let pid = std::process::id();

    let script = if prepared
        .asset_name
        .to_ascii_lowercase()
        .ends_with(".deb")
    {
        format!(
            "#!/bin/sh\n\
set -u\n\
OLD_PID={pid}\n\
i=0\n\
while [ $i -lt {attempts} ]; do\n\
  if ! kill -0 \"$OLD_PID\" 2>/dev/null; then break; fi\n\
  sleep 0.5\n\
  i=$((i + 1))\n\
done\n\
if pkexec /bin/sh -c 'dpkg -i \"$1\" || apt-get install -y \"$1\"' _ {pkg}; then\n\
  rm -f {pkg}\n\
  nohup /usr/bin/cicada >/dev/null 2>&1 &\n\
fi\n\
rm -f {self_script}\n",
            pid = pid,
            attempts = UPDATER_WAIT_ATTEMPTS,
            pkg = sh_single_quote(&prepared.package_path.to_string_lossy()),
            self_script = sh_single_quote(&script_path.to_string_lossy()),
        )
    } else {
        let install_dir = current_exe
            .parent()
            .ok_or_else(|| "无法定位当前程序目录".to_string())?;
        let stage_dir = prepared
            .updates_dir
            .join(format!("stage-{}", sanitize_path_segment(&prepared.version)));
        let _ = fs::remove_dir_all(&stage_dir);
        fs::create_dir_all(&stage_dir).map_err(|e| format!("创建临时解压目录失败: {e}"))?;

        let tar_out = Command::new("tar")
            .args(["-xzf"])
            .arg(&prepared.package_path)
            .arg("-C")
            .arg(&stage_dir)
            .output()
            .map_err(|e| format!("解压 tar.gz 失败: {e}"))?;
        if !tar_out.status.success() {
            let stderr = String::from_utf8_lossy(&tar_out.stderr);
            return Err(format!("解压安装包失败: {}", stderr.trim()));
        }

        let source_dir = find_dir_containing(&stage_dir, "cicada")
            .ok_or_else(|| "安装包中未找到 cicada 可执行文件".to_string())?;
        let writable = dir_is_writable(install_dir);
        let install_ops = format!(
            "install -m 755 {src}/cicada {exe}.new && mv -f {exe}.new {exe} && \
if [ -f {src}/bin/mihomo ]; then mkdir -p {dst}/bin && install -m 755 {src}/bin/mihomo {dst}/bin/mihomo.new && mv -f {dst}/bin/mihomo.new {dst}/bin/mihomo; fi",
            src = sh_single_quote(&source_dir.to_string_lossy()),
            dst = sh_single_quote(&install_dir.to_string_lossy()),
            exe = sh_single_quote(&current_exe.to_string_lossy()),
        );
        let copy_cmd = if writable {
            format!("if {install_ops}; then SWAP_OK=1; fi\n")
        } else {
            format!(
                "if pkexec /bin/sh -c {inner}; then SWAP_OK=1; fi\n",
                inner = sh_single_quote(&install_ops),
            )
        };

        format!(
            "#!/bin/sh\n\
set -u\n\
OLD_PID={pid}\n\
i=0\n\
while [ $i -lt {attempts} ]; do\n\
  if ! kill -0 \"$OLD_PID\" 2>/dev/null; then break; fi\n\
  sleep 0.5\n\
  i=$((i + 1))\n\
done\n\
SWAP_OK=0\n\
{copy_cmd}\
rm -rf {stage}\n\
if [ \"$SWAP_OK\" -eq 1 ]; then\n\
  rm -f {pkg}\n\
  nohup {exe} >/dev/null 2>&1 &\n\
fi\n\
rm -f {self_script}\n",
            pid = pid,
            attempts = UPDATER_WAIT_ATTEMPTS,
            copy_cmd = copy_cmd,
            exe = sh_single_quote(&current_exe.to_string_lossy()),
            stage = sh_single_quote(&stage_dir.to_string_lossy()),
            pkg = sh_single_quote(&prepared.package_path.to_string_lossy()),
            self_script = sh_single_quote(&script_path.to_string_lossy()),
        )
    };

    fs::write(&script_path, script.as_bytes()).map_err(|e| format!("写入更新脚本失败: {e}"))?;
    let _ = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700));

    Command::new("/bin/sh")
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动更新脚本失败: {e}"))?;

    Ok(InstallOutcome::Restarting)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_prefixes_and_prereleases() {
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(is_newer_version("0.1.1", "0.1.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.0.9", "0.1.0"));
        assert!(is_newer_version("0.2.0", "0.2.0-beta.1"));
        assert!(!is_newer_version("0.2.0-beta.1", "0.2.0"));
        assert!(is_newer_version("0.2.0-beta.10", "0.2.0-beta.2"));
    }

    #[test]
    fn parses_single_and_multi_line_sha256_files() {
        let hash_win = "6fc3b878f6fae66435f5faa014d4a8391848c58ec870e0ff9e571b87573890de";
        let hash_mac = "6ddefdc2cd37281f810fe16401173cf2d885f25cea6d97b42a6d5910f8a65cf7";
        let sums = format!(
            "{hash_mac}  Cicada-0.1.0-arm64.dmg\n\
             {hash_win}  Cicada-0.1.0-windows-x64.zip\n"
        );
        assert_eq!(
            parse_sha256_for_asset(&sums, "Cicada-0.1.0-windows-x64.zip").as_deref(),
            Some(hash_win)
        );
        assert_eq!(
            parse_sha256_for_asset(&sums, "Cicada-0.1.0-arm64.dmg").as_deref(),
            Some(hash_mac)
        );
        assert_eq!(
            parse_sha256_for_asset(hash_win, "anything.zip").as_deref(),
            Some(hash_win)
        );
        assert!(parse_sha256_for_asset(&sums, "nonexistent.zip").is_none());
    }

    #[test]
    fn selects_platform_assets_and_matching_checksums() {
        let assets = vec![
            GitHubAssetResp {
                name: "Cicada-0.2.0-arm64.dmg".into(),
                browser_download_url: "https://example.com/mac.dmg".into(),
                size: 100,
            },
            GitHubAssetResp {
                name: "Cicada-0.2.0-arm64.dmg.sha256".into(),
                browser_download_url: "https://example.com/mac.dmg.sha256".into(),
                size: 10,
            },
            GitHubAssetResp {
                name: "Cicada-0.2.0-windows-x64.zip".into(),
                browser_download_url: "https://example.com/win.zip".into(),
                size: 200,
            },
            GitHubAssetResp {
                name: "Cicada-0.2.0-linux-amd64.tar.gz".into(),
                browser_download_url: "https://example.com/linux.tar.gz".into(),
                size: 300,
            },
            GitHubAssetResp {
                name: "cicada_0.2.0_amd64.deb".into(),
                browser_download_url: "https://example.com/linux.deb".into(),
                size: 250,
            },
            GitHubAssetResp {
                name: "SHA256SUMS.txt".into(),
                browser_download_url: "https://example.com/SHA256SUMS.txt".into(),
                size: 50,
            },
        ];

        let mac = select_asset_for(&assets, "macos", "aarch64", false).expect("mac asset");
        assert_eq!(mac.name, "Cicada-0.2.0-arm64.dmg");
        assert_eq!(
            mac.sha256_url.as_deref(),
            Some("https://example.com/mac.dmg.sha256")
        );

        let win = select_asset_for(&assets, "windows", "x86_64", false).expect("win asset");
        assert_eq!(win.name, "Cicada-0.2.0-windows-x64.zip");
        assert_eq!(
            win.sha256_url.as_deref(),
            Some("https://example.com/SHA256SUMS.txt")
        );

        let lin_tar = select_asset_for(&assets, "linux", "x86_64", false).expect("linux tar");
        assert_eq!(lin_tar.name, "Cicada-0.2.0-linux-amd64.tar.gz");

        let lin_deb = select_asset_for(&assets, "linux", "x86_64", true).expect("linux deb");
        assert_eq!(lin_deb.name, "cicada_0.2.0_amd64.deb");
    }

    #[test]
    fn sanitizes_remote_version_for_path_segments() {
        assert_eq!(sanitize_path_segment("0.2.0"), "0.2.0");
        assert_eq!(sanitize_path_segment("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(sanitize_path_segment("..."), "latest");
    }
}
