use std::collections::HashSet;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_yaml::{Mapping, Value};

#[cfg(unix)]
use crate::contracts::CICADA_SOCKET_PATH;
use crate::contracts::{now_unix_secs, ProfileEntry};
use crate::storage::settings::{ensure_private_dir, set_private_file};
use crate::storage::AppSettings;

const INDEX_FILE: &str = "profiles_index.json";
const PROFILES_DIR: &str = "profiles";
const OVERRIDE_FILE: &str = "override.yaml";
const RUNTIME_FILE: &str = "runtime.yaml";

#[derive(Clone)]
pub struct ProfileStore {
    data_dir: PathBuf,
    entries: Vec<ProfileEntry>,
}

impl ProfileStore {
    pub fn load(data_dir: &Path) -> Self {
        let _ = ensure_private_dir(&data_dir.join(PROFILES_DIR));
        let path = data_dir.join(INDEX_FILE);
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<ProfileEntry>>(&s).ok())
            .unwrap_or_default();
        Self {
            data_dir: data_dir.to_path_buf(),
            entries,
        }
    }

    pub fn entries(&self) -> &[ProfileEntry] {
        &self.entries
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.data_dir.join(PROFILES_DIR)
    }

    pub fn override_path(&self) -> PathBuf {
        self.data_dir.join(OVERRIDE_FILE)
    }

    pub fn runtime_config_path(&self) -> PathBuf {
        self.data_dir.join(RUNTIME_FILE)
    }

    /// Keep the service's boot configuration in sync even if the original profile is gone.
    pub fn update_runtime_tun(&self, enabled: bool) -> Result<Value, String> {
        let path = self.runtime_config_path();
        let raw = fs::read_to_string(&path).map_err(|e| format!("读取运行配置失败: {e}"))?;
        let mut doc: Mapping = serde_yaml::from_str(&raw).map_err(|e| e.to_string())?;
        configure_tun(&mut doc, enabled);
        let yaml = serde_yaml::to_string(&doc).map_err(|e| e.to_string())?;
        if raw != yaml {
            self.write_runtime_config(&yaml)?;
        }
        Ok(doc.remove("tun").unwrap_or_default())
    }

    pub fn ensure_override_file(&self) -> Result<PathBuf, String> {
        ensure_private_dir(&self.data_dir)?;
        let path = self.override_path();
        if !path.exists() {
            let starter = "# Cicada YAML 合并覆写文件\n# 支持 prepend-rules / append-rules / 任意顶层 Mihomo 字段\n";
            fs::write(&path, starter).map_err(|e| format!("创建 override.yaml 失败: {e}"))?;
            set_private_file(&path);
        }
        Ok(path)
    }

    pub fn save_index(&self) -> Result<(), String> {
        ensure_private_dir(&self.data_dir)?;
        let path = self.data_dir.join(INDEX_FILE);
        let json = serde_json::to_string_pretty(&self.entries)
            .map_err(|e| format!("序列化配置索引失败: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("写入配置索引失败: {e}"))?;
        set_private_file(&path);
        Ok(())
    }

    pub fn add_remote_subscription(
        &mut self,
        name: &str,
        url: &str,
    ) -> Result<ProfileEntry, String> {
        let trimmed_url = url.trim();
        if !(trimmed_url.starts_with("http://") || trimmed_url.starts_with("https://")) {
            return Err("订阅地址须以 http:// 或 https:// 开头".to_string());
        }
        let (yaml, userinfo) = fetch_subscription(trimmed_url)?;
        let id = format!("sub-{}", now_unix_secs());
        let file_name = format!("{id}.yaml");
        let dir = self.profiles_dir();
        ensure_private_dir(&dir)?;
        let target = dir.join(&file_name);
        fs::write(&target, yaml.as_bytes()).map_err(|e| format!("保存订阅文件失败: {e}"))?;
        set_private_file(&target);

        let entry = ProfileEntry {
            id,
            name: if name.trim().is_empty() {
                derive_name_from_url(trimmed_url)
            } else {
                name.trim().to_string()
            },
            url: Some(trimmed_url.to_string()),
            file_name,
            updated_at: now_unix_secs(),
            update_interval_hours: Some(24),
            upload_used: userinfo.upload,
            download_used: userinfo.download,
            total_quota: userinfo.total,
            expire_ts: userinfo.expire,
        };
        self.entries.push(entry.clone());
        self.save_index()?;
        Ok(entry)
    }

    pub fn add_local_entry(
        &mut self,
        id: String,
        name: String,
        url: Option<String>,
        yaml_content: &str,
        update_interval_hours: Option<u64>,
    ) -> Result<ProfileEntry, String> {
        let file_name = format!("{id}.yaml");
        let dir = self.profiles_dir();
        ensure_private_dir(&dir)?;
        let target = dir.join(&file_name);
        fs::write(&target, yaml_content.as_bytes())
            .map_err(|e| format!("写入本地配置失败: {e}"))?;
        set_private_file(&target);

        let entry = ProfileEntry {
            id,
            name,
            url,
            file_name,
            updated_at: now_unix_secs(),
            update_interval_hours,
            upload_used: None,
            download_used: None,
            total_quota: None,
            expire_ts: None,
        };
        if let Some(pos) = self.entries.iter().position(|e| e.id == entry.id) {
            self.entries[pos] = entry.clone();
        } else {
            self.entries.push(entry.clone());
        }
        self.save_index()?;
        Ok(entry)
    }

    pub fn refresh_profile(&mut self, id: &str) -> Result<ProfileEntry, String> {
        let idx = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| "未找到指定配置".to_string())?;
        let Some(url) = self.entries[idx].url.clone() else {
            return Err("本地配置不支持远程更新".to_string());
        };
        let (yaml, userinfo) = fetch_subscription(&url)?;
        let target = self.profiles_dir().join(&self.entries[idx].file_name);
        fs::write(&target, yaml.as_bytes()).map_err(|e| format!("更新订阅文件失败: {e}"))?;
        set_private_file(&target);

        let entry = &mut self.entries[idx];
        entry.updated_at = now_unix_secs();
        if userinfo.total.is_some() {
            entry.upload_used = userinfo.upload;
            entry.download_used = userinfo.download;
            entry.total_quota = userinfo.total;
            entry.expire_ts = userinfo.expire;
        }
        let cloned = entry.clone();
        self.save_index()?;
        Ok(cloned)
    }

    pub fn insert_or_replace_entry(&mut self, entry: ProfileEntry) -> Result<(), String> {
        if let Some(pos) = self.entries.iter().position(|e| e.id == entry.id) {
            self.entries[pos] = entry;
        } else {
            self.entries.push(entry);
        }
        self.save_index()
    }

    pub fn profile_entry(&self, id: &str) -> Option<ProfileEntry> {
        self.entries.iter().find(|e| e.id == id).cloned()
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<(), String> {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let removed = self.entries.remove(pos);
            let _ = fs::remove_file(self.profiles_dir().join(removed.file_name));
            self.save_index()?;
        }
        Ok(())
    }

    pub fn profile_file_path(&self, id: &str) -> Option<PathBuf> {
        self.entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| self.profiles_dir().join(&e.file_name))
    }

    /// Generates `runtime.yaml` by merging active profile YAML + optional `override.yaml`
    /// and enforcing Cicada's IPC socket and `find-process-mode` setting.
    pub fn build_runtime_config(
        &self,
        profile_id: &str,
        settings: &AppSettings,
    ) -> Result<PathBuf, String> {
        let profile_path = self
            .profile_file_path(profile_id)
            .ok_or_else(|| "未找到当前激活的配置".to_string())?;
        let base_raw =
            fs::read_to_string(&profile_path).map_err(|e| format!("读取配置文件失败: {e}"))?;
        let override_raw = fs::read_to_string(self.override_path()).ok();

        let merged = merge_mihomo_yaml(
            &base_raw,
            override_raw.as_deref(),
            settings.mixed_port,
            settings.find_process_always,
            settings.effective_tun(),
        )?;
        self.write_runtime_config(&merged)
    }

    fn write_runtime_config(&self, yaml: &str) -> Result<PathBuf, String> {
        let out_path = self.runtime_config_path();
        ensure_private_dir(&self.data_dir)?;
        let tmp = out_path.with_extension("yaml.tmp");
        fs::write(&tmp, yaml.as_bytes()).map_err(|e| format!("写入 runtime.yaml 失败: {e}"))?;
        set_private_file(&tmp);
        fs::rename(tmp, &out_path).map_err(|e| format!("保存 runtime.yaml 失败: {e}"))?;
        Ok(out_path)
    }
}

pub fn merge_mihomo_yaml(
    base_yaml: &str,
    override_yaml: Option<&str>,
    mixed_port: u16,
    find_process_always: bool,
    tun_enabled: bool,
) -> Result<String, String> {
    let mut doc: Mapping = match serde_yaml::from_str::<Value>(base_yaml)
        .map_err(|e| format!("解析基础 YAML 失败: {e}"))?
    {
        Value::Mapping(m) => m,
        _ => return Err("基础配置根节点必须是 YAML Mapping".to_string()),
    };

    if let Some(ov_raw) = override_yaml {
        if !ov_raw.trim().is_empty() {
            if let Ok(Value::Mapping(ov_map)) = serde_yaml::from_str::<Value>(ov_raw) {
                apply_override(&mut doc, ov_map);
            }
        }
    }

    doc.insert(
        Value::String("mixed-port".to_string()),
        Value::Number(serde_yaml::Number::from(mixed_port)),
    );
    #[cfg(unix)]
    {
        doc.insert(
            Value::String("external-controller-unix".to_string()),
            Value::String(CICADA_SOCKET_PATH.to_string()),
        );
        doc.remove(Value::String("external-controller".to_string()));
    }
    #[cfg(not(unix))]
    {
        doc.insert(
            Value::String("external-controller".to_string()),
            Value::String("127.0.0.1:9097".to_string()),
        );
    }
    doc.insert(
        Value::String("find-process-mode".to_string()),
        Value::String(
            if find_process_always {
                "always"
            } else {
                "strict"
            }
            .to_string(),
        ),
    );

    configure_tun(&mut doc, tun_enabled);
    serde_yaml::to_string(&Value::Mapping(doc))
        .map_err(|e| format!("序列化 runtime.yaml 失败: {e}"))
}

fn configure_tun(doc: &mut Mapping, tun_enabled: bool) {
    if let Some(tun_map) = doc
        .get_mut(Value::String("tun".to_string()))
        .and_then(Value::as_mapping_mut)
    {
        tun_map.insert(
            Value::String("enable".to_string()),
            Value::Bool(tun_enabled),
        );
        if tun_enabled {
            tun_map
                .entry(Value::String("stack".to_string()))
                .or_insert_with(|| Value::String("mixed".to_string()));
            tun_map
                .entry(Value::String("auto-route".to_string()))
                .or_insert(Value::Bool(true));
            tun_map
                .entry(Value::String("auto-detect-interface".to_string()))
                .or_insert(Value::Bool(true));
        }
    } else if tun_enabled {
        let mut tun_map = Mapping::new();
        tun_map.insert(Value::String("enable".to_string()), Value::Bool(true));
        tun_map.insert(
            Value::String("stack".to_string()),
            Value::String("mixed".to_string()),
        );
        tun_map.insert(Value::String("auto-route".to_string()), Value::Bool(true));
        tun_map.insert(
            Value::String("auto-detect-interface".to_string()),
            Value::Bool(true),
        );
        doc.insert(Value::String("tun".to_string()), Value::Mapping(tun_map));
    }
    if tun_enabled {
        exclude_proxy_servers(doc);
    }
}

/// Keep transport packets to literal proxy addresses out of the TUN ingress.
fn exclude_proxy_servers(doc: &mut Mapping) {
    let servers: Vec<_> = doc
        .get("proxies")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|proxy| proxy.get("server")?.as_str()?.parse::<IpAddr>().ok())
        .map(|ip| match ip {
            IpAddr::V4(ip) => format!("{ip}/{}", u32::BITS),
            IpAddr::V6(ip) => format!("{ip}/{}", u128::BITS),
        })
        .collect();
    if servers.is_empty() {
        return;
    }
    let Some(tun) = doc.get_mut("tun").and_then(Value::as_mapping_mut) else {
        return;
    };
    let Some(routes) = tun
        .entry(Value::String("route-exclude-address".into()))
        .or_insert_with(|| Value::Sequence(Vec::new()))
        .as_sequence_mut()
    else {
        return;
    };
    let mut seen: HashSet<_> = routes
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    routes.extend(
        servers
            .into_iter()
            .filter(|cidr| seen.insert(cidr.clone()))
            .map(Value::String),
    );
}

fn apply_override(base: &mut Mapping, ov: Mapping) {
    for (k, v) in ov {
        match k.as_str() {
            Some("prepend-rules") => prepend_seq(base, "rules", v),
            Some("append-rules") => append_seq(base, "rules", v),
            Some("prepend-proxies") => prepend_seq(base, "proxies", v),
            Some("append-proxies") => append_seq(base, "proxies", v),
            _ => match (base.get_mut(&k), v) {
                (Some(Value::Mapping(base_sub)), Value::Mapping(ov_sub)) => {
                    for (sk, sv) in ov_sub {
                        base_sub.insert(sk, sv);
                    }
                }
                (_, val) => {
                    base.insert(k, val);
                }
            },
        }
    }
}

fn prepend_seq(base: &mut Mapping, target_key: &str, items: Value) {
    let Value::Sequence(mut prefix) = items else {
        return;
    };
    let k = Value::String(target_key.to_string());
    if let Some(Value::Sequence(existing)) = base.remove(&k) {
        prefix.extend(existing);
    }
    base.insert(k, Value::Sequence(prefix));
}

fn append_seq(base: &mut Mapping, target_key: &str, items: Value) {
    let Value::Sequence(suffix) = items else {
        return;
    };
    let k = Value::String(target_key.to_string());
    let mut existing = match base.remove(&k) {
        Some(Value::Sequence(seq)) => seq,
        _ => Vec::new(),
    };
    existing.extend(suffix);
    base.insert(k, Value::Sequence(existing));
}

#[derive(Default)]
struct SubUserInfo {
    upload: Option<u64>,
    download: Option<u64>,
    total: Option<u64>,
    expire: Option<i64>,
}

/// Downloads and persists a new remote subscription off the UI thread.
pub fn fetch_and_write_subscription(
    data_dir: &Path,
    name: &str,
    url: &str,
) -> Result<ProfileEntry, String> {
    let trimmed_url = url.trim();
    if !(trimmed_url.starts_with("http://") || trimmed_url.starts_with("https://")) {
        return Err("订阅地址须以 http:// 或 https:// 开头".to_string());
    }
    let (yaml, userinfo) = fetch_subscription(trimmed_url)?;
    let id = format!("sub-{}", now_unix_secs());
    let file_name = format!("{id}.yaml");
    let dir = data_dir.join(PROFILES_DIR);
    ensure_private_dir(&dir)?;
    let target = dir.join(&file_name);
    fs::write(&target, yaml.as_bytes()).map_err(|e| format!("保存订阅文件失败: {e}"))?;
    set_private_file(&target);

    Ok(ProfileEntry {
        id,
        name: if name.trim().is_empty() {
            derive_name_from_url(trimmed_url)
        } else {
            name.trim().to_string()
        },
        url: Some(trimmed_url.to_string()),
        file_name,
        updated_at: now_unix_secs(),
        update_interval_hours: Some(24),
        upload_used: userinfo.upload,
        download_used: userinfo.download,
        total_quota: userinfo.total,
        expire_ts: userinfo.expire,
    })
}

/// Refreshes an existing remote profile file off the UI thread.
pub fn refresh_and_write_profile(
    data_dir: &Path,
    mut entry: ProfileEntry,
) -> Result<ProfileEntry, String> {
    let Some(url) = entry.url.clone() else {
        return Err("本地配置不支持远程更新".to_string());
    };
    let (yaml, userinfo) = fetch_subscription(&url)?;
    let target = data_dir.join(PROFILES_DIR).join(&entry.file_name);
    fs::write(&target, yaml.as_bytes()).map_err(|e| format!("更新订阅文件失败: {e}"))?;
    set_private_file(&target);

    entry.updated_at = now_unix_secs();
    if userinfo.total.is_some() {
        entry.upload_used = userinfo.upload;
        entry.download_used = userinfo.download;
        entry.total_quota = userinfo.total;
        entry.expire_ts = userinfo.expire;
    }
    Ok(entry)
}

fn fetch_subscription(url: &str) -> Result<(String, SubUserInfo), String> {
    let resp = crate::mihomo::transport::shared_http_agent()
        .get(url)
        .timeout(Duration::from_secs(20))
        .set("User-Agent", "clash-verge/v2.0")
        .call()
        .map_err(|e| format!("拉取订阅失败: {e}"))?;
    let mut info = SubUserInfo::default();
    if let Some(hdr) = resp.header("subscription-userinfo") {
        for part in hdr.split(';') {
            if let Some((k, v)) = part.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "upload" => info.upload = val.parse().ok(),
                    "download" => info.download = val.parse().ok(),
                    "total" => info.total = val.parse().ok(),
                    "expire" => info.expire = val.parse().ok(),
                    _ => {}
                }
            }
        }
    }
    let body = resp
        .into_string()
        .map_err(|e| format!("读取订阅响应失败: {e}"))?;
    let _: Value =
        serde_yaml::from_str(&body).map_err(|e| format!("订阅内容不是合法 YAML: {e}"))?;
    Ok((body, info))
}

fn derive_name_from_url(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("新订阅")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_injects_find_process_always_and_prepends_rules() {
        let base = "port: 7890\nrules:\n  - MATCH,DIRECT\n";
        let ov = "prepend-rules:\n  - PROCESS-NAME,curl,DIRECT\n";
        let out = merge_mihomo_yaml(base, Some(ov), 7897, true, false).expect("merge");
        let parsed: Value = serde_yaml::from_str(&out).expect("parse out");
        assert_eq!(parsed["find-process-mode"], "always");
        assert_eq!(parsed["mixed-port"], 7897);
        let rules = parsed["rules"].as_sequence().expect("rules seq");
        assert_eq!(rules[0], "PROCESS-NAME,curl,DIRECT");
        assert_eq!(rules[1], "MATCH,DIRECT");
    }

    #[test]
    fn merge_respects_tun_toggle_while_preserving_custom_tun_fields() {
        let base = "tun:\n  enable: true\n  stack: gvisor\n  exclude-interface:\n    - utun4\n";
        let off = merge_mihomo_yaml(base, None, 7897, true, false).expect("merge off");
        let parsed_off: Value = serde_yaml::from_str(&off).expect("parse off");
        assert_eq!(parsed_off["tun"]["enable"], false);
        assert_eq!(parsed_off["tun"]["stack"], "gvisor");
        assert_eq!(parsed_off["tun"]["exclude-interface"][0], "utun4");

        let on = merge_mihomo_yaml(base, None, 7897, true, true).expect("merge on");
        let parsed_on: Value = serde_yaml::from_str(&on).expect("parse on");
        assert_eq!(parsed_on["tun"]["enable"], true);
        assert_eq!(parsed_on["tun"]["stack"], "gvisor");
        assert_eq!(parsed_on["tun"]["exclude-interface"][0], "utun4");
    }

    #[test]
    fn master_off_overrides_legacy_tun_and_resumes_with_routes() {
        let dir = std::env::temp_dir().join(format!(
            "cicada-tun-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        fs::create_dir(&dir).unwrap();
        let mut store = ProfileStore::load(&dir);
        let legacy = "tun: {enable: true, stack: gvisor}\nproxies: [{server: 192.0.2.1}]\n";
        let profile = store
            .add_local_entry("local".into(), "local".into(), None, legacy, None)
            .unwrap();
        let settings = AppSettings {
            system_proxy_enabled: false,
            tun_enabled: true,
            ..Default::default()
        };
        let runtime = store.build_runtime_config(&profile.id, &settings).unwrap();
        let read =
            || serde_yaml::from_str::<Value>(&fs::read_to_string(&runtime).unwrap()).unwrap();
        assert_eq!(read()["tun"]["enable"], false);
        fs::write(&runtime, legacy).unwrap();
        store.update_runtime_tun(false).unwrap();
        assert_eq!(read()["tun"]["enable"], false);
        let tun = store.update_runtime_tun(true).unwrap();
        assert_eq!(tun["enable"], true);
        assert_eq!(tun["stack"], "gvisor");
        assert_eq!(tun["route-exclude-address"][0], "192.0.2.1/32");
        assert_eq!(read()["tun"], tun);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tun_excludes_literal_node_addresses_after_merging_overrides() {
        let base = r#"
tun:
  route-exclude-address: [10.0.0.0/8, 192.0.2.1/32]
proxies:
  - {server: 192.0.2.1}
  - {server: 192.0.2.2}
  - {server: 192.0.2.2}
  - {server: example.com}
"#;
        let append = "append-proxies: [{server: '2001:db8::1'}]";
        let on = merge_mihomo_yaml(base, Some(append), 7897, true, true).unwrap();
        let mut doc: Mapping = serde_yaml::from_str(&on).unwrap();
        configure_tun(&mut doc, true);
        let routes = doc["tun"]["route-exclude-address"].as_sequence().unwrap();
        assert_eq!(
            routes,
            &[
                "10.0.0.0/8",
                "192.0.2.1/32",
                "192.0.2.2/32",
                "2001:db8::1/128"
            ]
        );
    }

    #[test]
    fn merge_keeps_reality_scientific_short_id_quoted_as_string() {
        let base = "proxies:\n  - name: p1\n    type: vless\n    reality-opts:\n      short-id: '12345e67'\n";
        let out = merge_mihomo_yaml(base, None, 7897, true, false).expect("merge");
        // Go's yaml.v3 treats unquoted `12345e67` as float64; verify serde_yaml keeps it quoted.
        assert!(
            out.contains("'12345e67'") || out.contains("\"12345e67\""),
            "short-id must stay quoted in serialized YAML:\n{out}"
        );
        let parsed: Value = serde_yaml::from_str(&out).expect("parse");
        assert_eq!(parsed["proxies"][0]["reality-opts"]["short-id"], "12345e67");
    }
}
