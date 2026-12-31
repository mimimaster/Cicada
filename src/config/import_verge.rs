use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_yaml::{Mapping, Value};

use crate::config::profiles::ProfileStore;
use crate::contracts::{
    now_unix_secs, ClashClientKind, DetectedClashSource, ProfileEntry, VergeImportReport,
};
use crate::mihomo::lifecycle::find_mihomo_binary;
use crate::storage::settings::{ensure_private_dir, set_private_file};
use crate::storage::AppSettings;

const GEO_DB_FILES: &[&str] = &["Country.mmdb", "ASN.mmdb", "geoip.dat", "geosite.dat"];
const SNAPSHOT_PROFILE_ID: &str = "verge-current-full";
const CONTROLLER_KEYS: &[&str] = &[
    "external-controller",
    "external-controller-unix",
    "external-controller-cors",
    "secret",
];
const OVERRIDE_PASSTHROUGH_KEYS: &[&str] = &["profile", "ipv6", "sniffer", "dns", "tun"];

pub fn default_clash_verge_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        let p = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("io.github.clash-verge-rev.clash-verge-rev");
        p.is_dir().then_some(p)
    }
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")?;
        let p = PathBuf::from(appdata).join("io.github.clash-verge-rev.clash-verge-rev");
        p.is_dir().then_some(p)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME")?;
        let p = PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("io.github.clash-verge-rev.clash-verge-rev");
        p.is_dir().then_some(p)
    }
}

/// Scans standard local directories for installed Clash / Mihomo desktop clients (read-only).
pub fn detect_clash_sources() -> Vec<DetectedClashSource> {
    let mut candidates: Vec<(ClashClientKind, PathBuf)> = Vec::new();
    if let Some(verge) = default_clash_verge_dir() {
        candidates.push((ClashClientKind::ClashVergeRev, verge));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push((
            ClashClientKind::MihomoParty,
            home.join("Library/Application Support/mihomo-party"),
        ));
        candidates.push((ClashClientKind::ClashX, home.join(".config/clash")));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push((
            ClashClientKind::MihomoParty,
            home.join(".config/mihomo-party"),
        ));
        candidates.push((ClashClientKind::ClashX, home.join(".config/clash")));
    }
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let appdata = PathBuf::from(appdata);
        candidates.push((ClashClientKind::MihomoParty, appdata.join("mihomo-party")));
    }

    candidates
        .into_iter()
        .filter(|(_, dir)| dir.is_dir())
        .filter_map(|(kind, dir)| {
            let info = inspect_clash_dir(&dir, kind);
            (info.profile_count > 0 || info.has_merged_snapshot).then_some(info)
        })
        .collect()
}

pub fn inspect_clash_dir(dir: &Path, kind: ClashClientKind) -> DetectedClashSource {
    let mut profile_count = 0usize;
    let mut script_count = 0usize;

    let profiles_yaml = dir.join("profiles.yaml");
    if let Ok(raw) = fs::read_to_string(&profiles_yaml) {
        if let Ok(doc) = serde_yaml::from_str::<Value>(&raw) {
            if let Some(items) = doc.get("items").and_then(Value::as_sequence) {
                for item in items {
                    let item_kind = item
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    match item_kind.as_str() {
                        "remote" | "local" => {
                            let file = item.get("file").and_then(Value::as_str).unwrap_or("");
                            if !file.is_empty() && dir.join("profiles").join(file).is_file() {
                                profile_count += 1;
                            }
                        }
                        "script" => script_count += 1,
                        _ => {}
                    }
                }
            }
        }
    } else if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() && is_yaml_file(&p) {
                profile_count += 1;
            }
        }
    }

    let has_merged_snapshot = snapshot_candidate_path(dir, kind).is_some();
    let geo_db_count = GEO_DB_FILES
        .iter()
        .filter(|name| dir.join(name).is_file())
        .count();

    DetectedClashSource {
        kind,
        dir: dir.to_path_buf(),
        profile_count,
        has_merged_snapshot,
        geo_db_count,
        script_count,
    }
}

fn snapshot_candidate_path(dir: &Path, kind: ClashClientKind) -> Option<PathBuf> {
    let candidates: &[&str] = match kind {
        ClashClientKind::ClashVergeRev | ClashClientKind::Custom => &["clash-verge.yaml"],
        ClashClientKind::MihomoParty => &["work/config.yaml", "config.yaml"],
        ClashClientKind::ClashX => &[],
    };
    candidates
        .iter()
        .map(|rel| dir.join(rel))
        .find(|p| p.is_file())
}

fn is_yaml_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "yaml" | "yml"))
}

/// Strips Clash controller keys line-by-line without re-serializing YAML so quoted strings
/// (such as REALITY scientific-looking `short-id: '12345e67'`) remain byte-for-byte intact.
fn strip_top_level_keys(raw: &str, keys: &[&str]) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut skipping = false;
    for line in raw.split_inclusive('\n') {
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        let is_top_key = !trimmed_end.is_empty()
            && !trimmed_end.starts_with([' ', '\t', '#'])
            && trimmed_end.contains(':');
        if is_top_key {
            let key = trimmed_end.split(':').next().unwrap_or("").trim();
            if keys.contains(&key) {
                skipping = true;
                continue;
            }
            skipping = false;
        } else if skipping {
            if trimmed_end.trim().is_empty() || trimmed_end.starts_with([' ', '\t']) {
                continue;
            }
            skipping = false;
        }
        out.push_str(line);
    }
    out
}

/// Extracts idempotent top-level enhancement blocks (`profile`, `ipv6`, `sniffer`, `dns`, `tun`)
/// from an already-parsed Clash config mapping without cloning or re-parsing the full document.
fn build_idempotent_override_yaml_from_map(mut map: Mapping) -> Option<String> {
    let mut ov = Mapping::new();
    for key in OVERRIDE_PASSTHROUGH_KEYS {
        let k = Value::String((*key).to_string());
        if let Some(v) = map.remove(&k) {
            ov.insert(k, v);
        }
    }
    if ov.is_empty() {
        return None;
    }
    let body = serde_yaml::to_string(&Value::Mapping(ov)).ok()?;
    Some(format!(
        "# Cicada YAML 合并覆写（从 Clash 迁移：保留 DNS / TUN / Sniffer / IPv6）\n{body}"
    ))
}

fn read_verge_bypass_domains(verge_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = vec![
        "127.0.0.1".to_string(),
        "192.168.0.0/16".to_string(),
        "10.0.0.0/8".to_string(),
        "172.16.0.0/12".to_string(),
        "100.64.0.0/10".to_string(),
        "localhost".to_string(),
        "*.local".to_string(),
        "*.ts.net".to_string(),
        "*.crashlytics.com".to_string(),
        "<local>".to_string(),
    ];
    let verge_yaml = verge_dir.join("verge.yaml");
    if let Ok(raw) = fs::read_to_string(verge_yaml) {
        if let Ok(doc) = serde_yaml::from_str::<Value>(&raw) {
            if let Some(bypass) = doc.get("system_proxy_bypass").and_then(Value::as_str) {
                for token in bypass.split([',', ';', '\n']) {
                    let t = token.trim();
                    if !t.is_empty() && !out.iter().any(|x| x == t) {
                        out.push(t.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Validates a generated `runtime.yaml` with `mihomo -t` (dry-run only; binds zero ports).
pub fn validate_runtime_config(data_dir: &Path, runtime_config: &Path) -> Result<(), String> {
    let Some(bin) = find_mihomo_binary(data_dir) else {
        return Ok(());
    };
    let out = Command::new(&bin)
        .arg("-t")
        .arg("-d")
        .arg(data_dir)
        .arg("-f")
        .arg(runtime_config)
        .output()
        .map_err(|e| format!("调用 mihomo -t 失败: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let detail = stderr
        .lines()
        .chain(stdout.lines())
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("配置校验未通过");
    Err(detail.trim().to_string())
}

#[derive(Clone)]
struct CurrentProfileMeta {
    name: String,
    upload: Option<u64>,
    download: Option<u64>,
    total: Option<u64>,
    expire: Option<i64>,
}

/// Full lossless read-only migration from Clash Verge Rev / Mihomo Party / ClashX into Cicada.
/// Never touches or stops the running Clash client.
pub fn import_from_clash_source(
    source_dir: &Path,
    kind: ClashClientKind,
    data_dir: &Path,
    store: &mut ProfileStore,
    settings: &AppSettings,
) -> Result<VergeImportReport, String> {
    ensure_private_dir(data_dir)?;
    let mut report = VergeImportReport {
        source_dir: source_dir.to_path_buf(),
        ..Default::default()
    };

    // 1. Copy Geo databases so Cicada boots completely offline.
    for geo in GEO_DB_FILES {
        let src = source_dir.join(geo);
        if src.is_file() {
            let dst = data_dir.join(geo);
            if fs::copy(&src, &dst).is_ok() {
                set_private_file(&dst);
                report.copied_geo_dbs += 1;
            }
        }
    }

    // 2. Read profiles.yaml metadata (if present) for current profile name & quota info.
    let profiles_yaml_path = source_dir.join("profiles.yaml");
    let profiles_doc = fs::read_to_string(&profiles_yaml_path)
        .ok()
        .and_then(|raw| serde_yaml::from_str::<Value>(&raw).ok());
    let current_uid = profiles_doc
        .as_ref()
        .and_then(|d| d.get("current"))
        .and_then(Value::as_str)
        .map(String::from);

    let mut current_meta: Option<CurrentProfileMeta> = None;
    if let Some(items) = profiles_doc
        .as_ref()
        .and_then(|d| d.get("items"))
        .and_then(Value::as_sequence)
    {
        if let Some(ref cur) = current_uid {
            for item in items {
                if item.get("uid").and_then(Value::as_str) == Some(cur.as_str()) {
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("当前配置")
                        .to_string();
                    let extra = item.get("extra");
                    current_meta = Some(CurrentProfileMeta {
                        name,
                        upload: extra.and_then(|e| e.get("upload")).and_then(Value::as_u64),
                        download: extra
                            .and_then(|e| e.get("download"))
                            .and_then(Value::as_u64),
                        total: extra.and_then(|e| e.get("total")).and_then(Value::as_u64),
                        expire: extra.and_then(|e| e.get("expire")).and_then(Value::as_i64),
                    });
                    break;
                }
            }
        }
    }

    // 3. Import currently active merged snapshot (line-preserving to keep REALITY quotes intact).
    let mut wrote_clean_override = false;
    if let Some(snap_path) = snapshot_candidate_path(source_dir, kind) {
        if let Ok(raw_snap) = fs::read_to_string(&snap_path) {
            if let Ok(Value::Mapping(snap_map)) = serde_yaml::from_str::<Value>(&raw_snap) {
                let cleaned = strip_top_level_keys(&raw_snap, CONTROLLER_KEYS);
                let meta = current_meta.clone().unwrap_or_else(|| CurrentProfileMeta {
                    name: kind.label().to_string(),
                    upload: None,
                    download: None,
                    total: None,
                    expire: None,
                });
                let disp_name = format!("{} · 完整迁移配置", meta.name);
                let file_name = format!("{SNAPSHOT_PROFILE_ID}.yaml");
                let dir = store.profiles_dir();
                ensure_private_dir(&dir)?;
                let target = dir.join(&file_name);
                fs::write(&target, cleaned.as_bytes())
                    .map_err(|e| format!("写入完整迁移配置失败: {e}"))?;
                set_private_file(&target);

                let entry = ProfileEntry {
                    id: SNAPSHOT_PROFILE_ID.to_string(),
                    name: disp_name,
                    url: None,
                    file_name,
                    updated_at: now_unix_secs(),
                    update_interval_hours: None,
                    upload_used: meta.upload,
                    download_used: meta.download,
                    total_quota: meta.total,
                    expire_ts: meta.expire,
                };
                store.insert_or_replace_entry(entry)?;
                report.imported_snapshot = true;
                report.imported_profiles += 1;
                report.active_profile_id = Some(SNAPSHOT_PROFILE_ID.to_string());

                if let Some(ov_yaml) = build_idempotent_override_yaml_from_map(snap_map) {
                    let ov_path = store.override_path();
                    fs::write(&ov_path, ov_yaml.as_bytes())
                        .map_err(|e| format!("写入 override.yaml 失败: {e}"))?;
                    set_private_file(&ov_path);
                    report.imported_merge = true;
                    wrote_clean_override = true;
                }
            }
        }
    }

    // 4. Import raw remote/local profiles (from profiles.yaml or standalone YAML files).
    let mut single_merge: Option<String> = None;
    if let Some(items) = profiles_doc
        .as_ref()
        .and_then(|d| d.get("items"))
        .and_then(Value::as_sequence)
    {
        let profiles_dir = source_dir.join("profiles");
        for item in items {
            let item_kind = item
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let uid = item.get("uid").and_then(Value::as_str).unwrap_or("");
            let raw_name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(uid)
                .to_string();
            let file = item.get("file").and_then(Value::as_str).unwrap_or("");
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from);

            match item_kind.as_str() {
                "remote" | "local" => {
                    if uid.is_empty() || file.is_empty() {
                        continue;
                    }
                    let src_file = profiles_dir.join(file);
                    if let Ok(content) = fs::read_to_string(&src_file) {
                        let id = format!("verge-{uid}");
                        let is_cur = current_uid.as_deref() == Some(uid);
                        let disp_name = if is_cur && report.imported_snapshot {
                            format!("{raw_name}（原始订阅）")
                        } else {
                            raw_name
                        };
                        let extra = item.get("extra");
                        let file_name = format!("{id}.yaml");
                        let dir = store.profiles_dir();
                        ensure_private_dir(&dir)?;
                        let target = dir.join(&file_name);
                        if fs::write(&target, content.as_bytes()).is_ok() {
                            set_private_file(&target);
                            let entry = ProfileEntry {
                                id: id.clone(),
                                name: disp_name,
                                url,
                                file_name,
                                updated_at: item
                                    .get("updated")
                                    .and_then(Value::as_i64)
                                    .unwrap_or_else(now_unix_secs),
                                update_interval_hours: if item_kind == "remote" {
                                    Some(24)
                                } else {
                                    None
                                },
                                upload_used: extra
                                    .and_then(|e| e.get("upload"))
                                    .and_then(Value::as_u64),
                                download_used: extra
                                    .and_then(|e| e.get("download"))
                                    .and_then(Value::as_u64),
                                total_quota: extra
                                    .and_then(|e| e.get("total"))
                                    .and_then(Value::as_u64),
                                expire_ts: extra
                                    .and_then(|e| e.get("expire"))
                                    .and_then(Value::as_i64),
                            };
                            if store.insert_or_replace_entry(entry).is_ok() {
                                report.imported_profiles += 1;
                                if report.active_profile_id.is_none() || (is_cur && !report.imported_snapshot) {
                                    report.active_profile_id = Some(id);
                                }
                            }
                        }
                    }
                }
                "merge" => {
                    if !wrote_clean_override && !file.is_empty() {
                        let src_file = profiles_dir.join(file);
                        if let Ok(content) = fs::read_to_string(&src_file) {
                            if !content.trim().is_empty()
                                && serde_yaml::from_str::<Value>(&content)
                                    .is_ok_and(|v| v.is_mapping())
                            {
                                single_merge = Some(content);
                            }
                        }
                    }
                }
                "script" => {
                    report.skipped_scripts.push(if !raw_name.is_empty() {
                        raw_name
                    } else {
                        file.to_string()
                    });
                }
                _ => {}
            }
        }
    } else if let Ok(rd) = fs::read_dir(source_dir) {
        // Standalone ClashX / custom directory with YAML files directly inside.
        let mut yaml_paths: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && is_yaml_file(p))
            .collect();
        yaml_paths.sort();
        for path in yaml_paths {
            if let Ok(entry) = import_local_yaml_file(&path, store) {
                report.imported_profiles += 1;
                if report.active_profile_id.is_none() {
                    report.active_profile_id = Some(entry.id);
                }
            }
        }
    }

    if !wrote_clean_override {
        if let Some(merge_yaml) = single_merge {
            let ov_path = store.override_path();
            fs::write(&ov_path, merge_yaml.as_bytes())
                .map_err(|e| format!("写入 override.yaml 失败: {e}"))?;
            set_private_file(&ov_path);
            report.imported_merge = true;
        }
    }

    if report.imported_profiles == 0 {
        return Err(format!("在 {} 中未找到可导入的 YAML 配置", source_dir.display()));
    }

    // 5. Sync bypass domains from Clash Verge if present.
    if kind == ClashClientKind::ClashVergeRev {
        report.synced_bypass = Some(read_verge_bypass_domains(source_dir));
    }

    // 6. Build runtime.yaml and dry-run validate with `mihomo -t` (never binds ports).
    if let Some(ref active_id) = report.active_profile_id {
        let mut dry_settings = settings.clone();
        dry_settings.active_profile_id = Some(active_id.clone());
        match store.build_runtime_config(active_id, &dry_settings) {
            Ok(rt_path) => match validate_runtime_config(data_dir, &rt_path) {
                Ok(()) => report.validated_ok = Some(true),
                Err(err) => {
                    report.validated_ok = Some(false);
                    report.validation_error = Some(err);
                }
            },
            Err(err) => {
                report.validated_ok = Some(false);
                report.validation_error = Some(err);
            }
        }
    }

    Ok(report)
}

/// Imports a standalone local `.yaml`/`.yml` file into `ProfileStore`.
pub fn import_local_yaml_file(path: &Path, store: &mut ProfileStore) -> Result<ProfileEntry, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取配置失败: {e}"))?;
    let parsed: Value =
        serde_yaml::from_str(&raw).map_err(|e| format!("YAML 格式错误: {e}"))?;
    if !parsed.is_mapping() {
        return Err("配置文件根节点必须是 YAML Mapping".to_string());
    }
    let cleaned = strip_top_level_keys(&raw, CONTROLLER_KEYS);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("本地配置")
        .to_string();
    let slug: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let id = format!("local-{}-{}", slug.trim_matches('-'), now_unix_secs());
    store.add_local_entry(id, stem, None, &cleaned, None)
}

/// Backward-compatible Clash Verge Rev one-shot migration helper.
pub fn import_from_clash_verge(
    verge_dir: &Path,
    store: &mut ProfileStore,
) -> Result<VergeImportReport, String> {
    let data_dir = store
        .override_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let settings = AppSettings::load(&data_dir);
    import_from_clash_source(
        verge_dir,
        ClashClientKind::ClashVergeRev,
        &data_dir,
        store,
        &settings,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_controller_keys_preserves_reality_short_id_quotes() {
        let sample = "\
mixed-port: 7897
external-controller: 127.0.0.1:9097
secret: top-secret
external-controller-cors:
  allow-private-network: true
  allow-origins:
    - http://localhost
proxies:
  - name: node1
    type: vless
    reality-opts:
      short-id: '12345e67'
";
        let cleaned = strip_top_level_keys(sample, CONTROLLER_KEYS);
        assert!(!cleaned.contains("external-controller"));
        assert!(!cleaned.contains("top-secret"));
        assert!(cleaned.contains("short-id: '12345e67'"));
        assert!(cleaned.contains("mixed-port: 7897"));
    }

    #[test]
    fn imports_remote_local_merge_and_skips_js_scripts() {
        let base = std::env::temp_dir().join(format!(
            "cicada-verge-import-{}-{}",
            std::process::id(),
            crate::contracts::now_unix_secs()
        ));
        let verge_dir = base.join("verge");
        let verge_profiles = verge_dir.join("profiles");
        let target_dir = base.join("cicada");
        fs::create_dir_all(&verge_profiles).expect("mkdir");

        let index = r#"
current: r1
items:
  - uid: r1
    type: remote
    name: Airport A
    url: https://example.com/sub.yaml
    file: r1.yaml
  - uid: l1
    type: local
    name: Local Home
    file: l1.yaml
  - uid: m1
    type: merge
    name: My Rules
    file: m1.yaml
  - uid: s1
    type: script
    name: Fancy JS Override
    file: s1.js
"#;
        fs::write(verge_dir.join("profiles.yaml"), index).expect("write index");
        fs::write(verge_profiles.join("r1.yaml"), "port: 7890\n").expect("r1");
        fs::write(verge_profiles.join("l1.yaml"), "port: 7891\n").expect("l1");
        fs::write(
            verge_profiles.join("m1.yaml"),
            "prepend-rules:\n  - MATCH,DIRECT\n",
        )
        .expect("m1");
        fs::write(verge_profiles.join("s1.js"), "function main(c){return c;}").expect("s1");

        let mut store = ProfileStore::load(&target_dir);
        let report = import_from_clash_verge(&verge_dir, &mut store).expect("import");
        assert_eq!(report.imported_profiles, 2);
        assert!(report.imported_merge);
        assert_eq!(report.skipped_scripts, vec!["Fancy JS Override"]);
        assert_eq!(store.entries().len(), 2);
        assert!(store.override_path().is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn imports_full_snapshot_geo_dbs_and_idempotent_override() {
        let base = std::env::temp_dir().join(format!(
            "cicada-verge-snap-{}-{}",
            std::process::id(),
            crate::contracts::now_unix_secs()
        ));
        let verge_dir = base.join("verge");
        let verge_profiles = verge_dir.join("profiles");
        let target_dir = base.join("cicada");
        fs::create_dir_all(&verge_profiles).expect("mkdir");

        fs::write(
            verge_dir.join("profiles.yaml"),
            "current: r1\nitems:\n  - uid: r1\n    type: remote\n    name: Cloud\n    file: r1.yaml\n",
        )
        .expect("profiles.yaml");
        fs::write(verge_profiles.join("r1.yaml"), "mixed-port: 7897\n").expect("r1");
        fs::write(
            verge_dir.join("clash-verge.yaml"),
            "mixed-port: 7897\nexternal-controller: 127.0.0.1:9097\nipv6: true\ntun:\n  enable: true\n  stack: gvisor\nproxies:\n  - name: p1\n    type: vless\n    reality-opts:\n      short-id: '12345e67'\n",
        )
        .expect("clash-verge.yaml");
        fs::write(verge_dir.join("Country.mmdb"), b"mock-mmdb").expect("mmdb");

        let mut store = ProfileStore::load(&target_dir);
        let settings = AppSettings::default();
        let report = import_from_clash_source(
            &verge_dir,
            ClashClientKind::ClashVergeRev,
            &target_dir,
            &mut store,
            &settings,
        )
        .expect("import");

        assert!(report.imported_snapshot);
        assert_eq!(report.copied_geo_dbs, 1);
        assert_eq!(report.active_profile_id.as_deref(), Some(SNAPSHOT_PROFILE_ID));
        assert!(target_dir.join("Country.mmdb").is_file());
        let snap_raw =
            fs::read_to_string(target_dir.join("profiles/verge-current-full.yaml")).expect("snap");
        assert!(snap_raw.contains("short-id: '12345e67'"));
        assert!(!snap_raw.contains("external-controller"));
        let ov_raw = fs::read_to_string(store.override_path()).expect("ov");
        assert!(ov_raw.contains("stack: gvisor"));
        assert!(!ov_raw.contains("proxies:"));

        let _ = fs::remove_dir_all(&base);
    }
}
