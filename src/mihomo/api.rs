use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::contracts::{
    infer_node_region_flag, is_info_node_name, protocol_badge_text, ActiveConnection, DelayStatus,
    ProxiesSnapshot, ProxyGroup, ProxyMode, ProxyNode, DEFAULT_DELAY_TIMEOUT_MS,
};
use crate::mihomo::app_norm::{classify_route_borrowed, normalize_app_borrowed};
use crate::mihomo::transport::ControllerEndpoint;

const API_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Deserialize)]
struct VersionResp<'a> {
    #[serde(default, borrow)]
    version: Cow<'a, str>,
}

#[derive(Deserialize)]
struct ConfigTunResp {
    #[serde(default)]
    enable: bool,
}

#[derive(Deserialize)]
struct ConfigStateResp<'a> {
    #[serde(default, borrow)]
    mode: Cow<'a, str>,
    #[serde(default)]
    tun: Option<ConfigTunResp>,
    #[serde(rename = "find-process-mode", default, borrow)]
    find_process_mode: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct DelayResp {
    delay: Option<u64>,
}

#[derive(Deserialize)]
struct ProxyHistoryEntry {
    #[serde(default)]
    delay: u64,
}

#[derive(Deserialize)]
struct RawProxyItem {
    #[serde(rename = "type", default)]
    item_type: String,
    #[serde(default)]
    history: Vec<ProxyHistoryEntry>,
    #[serde(default)]
    all: Option<Vec<String>>,
    #[serde(default)]
    now: String,
}

#[derive(Deserialize)]
struct RawProxiesResp {
    #[serde(default)]
    proxies: HashMap<String, RawProxyItem>,
}

#[derive(Deserialize)]
pub(crate) struct RawConnectionsSnapshot<'a> {
    #[serde(rename = "uploadTotal", default)]
    pub upload_total: u64,
    #[serde(rename = "downloadTotal", default)]
    pub download_total: u64,
    #[serde(default, borrow)]
    pub connections: Option<Vec<RawConnection<'a>>>,
}

#[derive(Deserialize)]
pub(crate) struct RawConnection<'a> {
    #[serde(default, borrow)]
    pub id: Cow<'a, str>,
    #[serde(default, borrow)]
    pub metadata: RawConnMeta<'a>,
    #[serde(default, borrow)]
    pub chains: Vec<Cow<'a, str>>,
    #[serde(default, borrow)]
    pub rule: Cow<'a, str>,
    #[serde(rename = "rulePayload", default, borrow)]
    pub rule_payload: Cow<'a, str>,
    #[serde(default)]
    pub upload: u64,
    #[serde(default)]
    pub download: u64,
}

#[derive(Deserialize, Default)]
pub(crate) struct RawConnMeta<'a> {
    #[serde(default, borrow)]
    pub host: Cow<'a, str>,
    #[serde(rename = "destinationIP", default, borrow)]
    pub destination_ip: Cow<'a, str>,
    #[serde(rename = "destinationPort", default, borrow)]
    pub destination_port: Cow<'a, str>,
    #[serde(default, borrow)]
    pub network: Cow<'a, str>,
    #[serde(default, borrow)]
    pub process: Cow<'a, str>,
    #[serde(rename = "processPath", default, borrow)]
    pub process_path: Cow<'a, str>,
}

#[derive(Clone)]
pub struct MihomoApi {
    endpoint: ControllerEndpoint,
}

impl MihomoApi {
    pub fn new(endpoint: ControllerEndpoint) -> Self {
        Self { endpoint }
    }

    pub fn endpoint(&self) -> &ControllerEndpoint {
        &self.endpoint
    }

    pub fn version(&self) -> Result<String, String> {
        let (status, body) =
            self.endpoint
                .http_request("GET", "/version", None, Duration::from_millis(800))?;
        if status != 200 {
            return Err(format!("/version 返回状态 {status}"));
        }
        let resp: VersionResp<'_> =
            serde_json::from_str(&body).map_err(|e| format!("解析 /version 失败: {e}"))?;
        if resp.version.is_empty() {
            return Err("响应缺少 version 字段，非 Mihomo 接口".to_string());
        }
        Ok(resp.version.into_owned())
    }

    pub fn get_config_state(&self) -> Result<(ProxyMode, bool, String), String> {
        let (status, body) = self
            .endpoint
            .http_request("GET", "/configs", None, API_TIMEOUT)?;
        if status != 200 {
            return Err(format!("/configs 返回状态 {status}"));
        }
        let resp: ConfigStateResp<'_> =
            serde_json::from_str(&body).map_err(|e| format!("解析 /configs 失败: {e}"))?;
        let mode = if resp.mode.is_empty() {
            ProxyMode::Rule
        } else {
            ProxyMode::parse_api(&resp.mode)
        };
        let tun_enabled = resp.tun.is_some_and(|t| t.enable);
        let find_process_mode = resp
            .find_process_mode
            .map(Cow::into_owned)
            .unwrap_or_else(|| "strict".to_string());
        Ok((mode, tun_enabled, find_process_mode))
    }

    pub fn set_mode(&self, mode: ProxyMode) -> Result<(), String> {
        let body = json!({ "mode": mode.as_api_str() }).to_string();
        self.patch_configs(&body)
    }

    pub fn set_tun_enabled(&self, enabled: bool) -> Result<(), String> {
        let body = json!({ "tun": { "enable": enabled } }).to_string();
        self.patch_configs(&body)?;
        self.verify_tun(enabled)
    }

    /// Change only the TUN listener, preserving the live policy mode and selected nodes.
    pub fn enable_managed_tun(&self, tun: &serde_yaml::Value) -> Result<(), String> {
        let mut patch = json!({ "enable": true });
        for key in [
            "route-exclude-address",
            "auto-route",
            "auto-detect-interface",
            "stack",
        ] {
            if let Some(value) = tun.get(key) {
                patch[key] = serde_json::to_value(value).map_err(|e| e.to_string())?;
            }
        }
        self.patch_configs(&json!({ "tun": patch }).to_string())?;
        self.verify_tun(true)
    }

    fn verify_tun(&self, enabled: bool) -> Result<(), String> {
        if self.get_config_state()?.1 != enabled {
            return Err("内核未切换到请求的 TUN 状态".to_string());
        }
        Ok(())
    }

    pub fn set_find_process_mode(&self, mode: &str) -> Result<(), String> {
        let body = json!({ "find-process-mode": mode }).to_string();
        self.patch_configs(&body)
    }

    fn patch_configs(&self, json_body: &str) -> Result<(), String> {
        let (status, body) =
            self.endpoint
                .http_request("PATCH", "/configs", Some(json_body), API_TIMEOUT)?;
        if status != 200 && status != 204 {
            return Err(format!("PATCH /configs 失败 ({status}): {body}"));
        }
        Ok(())
    }

    pub fn reload_config_path(&self, config_path: &str) -> Result<(), String> {
        let payload = json!({ "path": config_path }).to_string();
        let (status, body) = self.endpoint.http_request(
            "PUT",
            "/configs?force=true",
            Some(&payload),
            Duration::from_secs(10),
        )?;
        if status != 200 && status != 204 {
            return Err(format!("重载配置失败 ({status}): {body}"));
        }
        Ok(())
    }

    pub fn get_proxies(&self) -> Result<ProxiesSnapshot, String> {
        let (status, body) = self
            .endpoint
            .http_request("GET", "/proxies", None, API_TIMEOUT)?;
        if status != 200 {
            return Err(format!("/proxies 返回状态 {status}"));
        }
        let resp: RawProxiesResp =
            serde_json::from_str(&body).map_err(|e| format!("解析 /proxies 失败: {e}"))?;
        if resp.proxies.is_empty() {
            return Ok(ProxiesSnapshot::default());
        }

        // Intern all proxy names as `Arc<str>` once so every group's `all` list shares
        // allocations with `nodes` instead of duplicating `groups × nodes` Strings.
        let mut interned: HashMap<String, Arc<str>> = HashMap::with_capacity(resp.proxies.len());
        let mut nodes: HashMap<Arc<str>, ProxyNode> = HashMap::with_capacity(resp.proxies.len());
        let mut raw_groups: Vec<(String, String, String, Vec<String>)> = Vec::new();

        for (name, item) in resp.proxies {
            let history_delay = match item.history.last() {
                Some(e) if e.delay > 0 => DelayStatus::Ok(e.delay as u32),
                Some(_) => DelayStatus::Timeout,
                None => DelayStatus::Untested,
            };

            let arc_name: Arc<str> = Arc::from(name.as_str());
            let protocol_badge = protocol_badge_text(&item.item_type);
            let is_info_node = is_info_node_name(&name);
            let region_flag = infer_node_region_flag(&name, &item.item_type, is_info_node);

            if let Some(all_names) = item.all {
                raw_groups.push((name.clone(), item.item_type.clone(), item.now, all_names));
            }

            interned.insert(name, Arc::clone(&arc_name));
            nodes.insert(
                Arc::clone(&arc_name),
                ProxyNode {
                    name: arc_name,
                    node_type: item.item_type,
                    protocol_badge,
                    region_flag,
                    is_info_node,
                    delay: history_delay,
                    testing: false,
                },
            );
        }

        let mut groups = Vec::with_capacity(raw_groups.len());
        for (name, group_type, now, all_names) in raw_groups {
            let all: Vec<Arc<str>> = all_names
                .into_iter()
                .map(|n| {
                    interned
                        .get(&n)
                        .cloned()
                        .unwrap_or_else(|| Arc::from(n.as_str()))
                })
                .collect();
            groups.push(ProxyGroup {
                name,
                group_type,
                now,
                all,
            });
        }

        groups.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(ProxiesSnapshot {
            groups,
            nodes,
            revision: 1,
        })
    }

    pub fn select_proxy(&self, group: &str, node: &str) -> Result<(), String> {
        let encoded_group = url_encode_path_segment(group);
        let path = format!("/proxies/{encoded_group}");
        let body = json!({ "name": node }).to_string();
        let (status, resp) = self
            .endpoint
            .http_request("PUT", &path, Some(&body), API_TIMEOUT)?;
        if status != 200 && status != 204 {
            return Err(format!("切换节点失败 ({status}): {resp}"));
        }
        Ok(())
    }

    pub fn test_proxy_delay(&self, name: &str, test_url: &str) -> Result<u32, String> {
        let encoded_name = url_encode_path_segment(name);
        let encoded_url = url_encode_query_value(test_url);
        let path = format!(
            "/proxies/{encoded_name}/delay?timeout={DEFAULT_DELAY_TIMEOUT_MS}&url={encoded_url}"
        );
        let (status, body) = self.endpoint.http_request(
            "GET",
            &path,
            None,
            Duration::from_millis(DEFAULT_DELAY_TIMEOUT_MS + 1500),
        )?;
        if status != 200 {
            return Err(format!("测速失败 ({status})"));
        }
        let resp: DelayResp =
            serde_json::from_str(&body).map_err(|e| format!("解析延迟失败: {e}"))?;
        let delay = resp
            .delay
            .filter(|&d| d > 0)
            .ok_or_else(|| "超时".to_string())?;
        Ok(delay as u32)
    }

    pub fn close_connection(&self, id: &str) -> Result<(), String> {
        let path = format!("/connections/{}", url_encode_path_segment(id));
        let (status, _) = self
            .endpoint
            .http_request("DELETE", &path, None, API_TIMEOUT)?;
        if status != 200 && status != 204 {
            return Err(format!("断开连接失败 ({status})"));
        }
        Ok(())
    }

    pub fn close_all_connections(&self) -> Result<(), String> {
        let (status, _) =
            self.endpoint
                .http_request("DELETE", "/connections", None, API_TIMEOUT)?;
        if status != 200 && status != 204 {
            return Err(format!("断开全部连接失败 ({status})"));
        }
        Ok(())
    }
}

pub(crate) fn parse_raw_connections_snapshot(raw_json: &str) -> Option<RawConnectionsSnapshot<'_>> {
    serde_json::from_str(raw_json).ok()
}

pub(crate) fn raw_conn_to_active(
    c: &RawConnection<'_>,
    app_display_name: &str,
    is_proxy: bool,
) -> ActiveConnection {
    let rule = if c.rule_payload.is_empty() {
        c.rule.as_ref().to_string()
    } else {
        let mut s = String::with_capacity(c.rule.len() + 1 + c.rule_payload.len());
        s.push_str(&c.rule);
        s.push(':');
        s.push_str(&c.rule_payload);
        s
    };
    ActiveConnection {
        id: c.id.as_ref().to_string(),
        host: c.metadata.host.as_ref().to_string(),
        destination_ip: c.metadata.destination_ip.as_ref().to_string(),
        destination_port: c.metadata.destination_port.as_ref().to_string(),
        network: c.metadata.network.as_ref().to_string(),
        process: c.metadata.process.as_ref().to_string(),
        process_path: c.metadata.process_path.as_ref().to_string(),
        app_display_name: app_display_name.to_string(),
        rule,
        chains: c.chains.iter().map(|ch| ch.as_ref().to_string()).collect(),
        is_proxy,
        upload: c.upload,
        download: c.download,
    }
}

pub fn parse_connections_snapshot(raw_json: &str) -> Option<(u64, u64, Vec<ActiveConnection>)> {
    let raw = parse_raw_connections_snapshot(raw_json)?;
    let conns = raw.connections.unwrap_or_default();
    let mut list = Vec::with_capacity(conns.len());
    for c in &conns {
        let route = classify_route_borrowed(&c.chains);
        let norm = normalize_app_borrowed(&c.metadata.process, &c.metadata.process_path);
        list.push(raw_conn_to_active(c, norm.display_name, route.route_type == 1));
    }
    Some((raw.upload_total, raw.download_total, list))
}

fn url_encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_char(b >> 4));
            out.push(hex_char(b & 0x0f));
        }
    }
    out
}

fn url_encode_query_value(s: &str) -> String {
    url_encode_path_segment(s)
}

fn hex_char(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn tun_patch_preserves_other_settings_and_verifies_live_state() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::UnixListener;

        let sock =
            std::env::temp_dir().join(format!("cicada-tun-test-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut patches = Vec::new();
            for expected in [true, false] {
                let (mut conn, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut conn);
                let mut headers = Vec::new();
                for line in reader.by_ref().lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    headers.push(line);
                }
                assert!(headers[0].starts_with("PATCH /configs "));
                let len = headers
                    .iter()
                    .find_map(|h| h.strip_prefix("Content-Length: "))
                    .unwrap();
                let mut body = vec![0; len.parse().unwrap()];
                reader.read_exact(&mut body).unwrap();
                let patch = serde_json::from_slice::<serde_json::Value>(&body).unwrap();
                assert_eq!(patch["tun"]["enable"], expected);
                patches.push(patch);
                conn.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
                drop(conn);
                let (mut conn, _) = listener.accept().unwrap();
                let reader = BufReader::new(&mut conn);
                let mut lines = reader.lines();
                assert!(lines.next().unwrap().unwrap().starts_with("GET /configs "));
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                // Simulate a kernel accepting the disable request but leaving TUN active.
                let body = r#"{"tun":{"enable":true}}"#;
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            patches
        });
        let api = MihomoApi::new(ControllerEndpoint::UnixSocket {
            path: sock.clone(),
            secret: String::new(),
        });
        let tun = serde_yaml::from_str("route-exclude-address: [192.0.2.1/32]").unwrap();
        api.enable_managed_tun(&tun).unwrap();
        assert!(api.set_tun_enabled(false).is_err());
        let patches = server.join().unwrap();
        std::fs::remove_file(sock).unwrap();
        assert_eq!(
            patches[0],
            json!({"tun":{"enable":true, "route-exclude-address":["192.0.2.1/32"]}})
        );
        assert_eq!(patches[1], json!({"tun":{"enable":false}}));
    }

    #[test]
    fn version_rejects_json_without_version_field() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let sock = std::env::temp_dir().join(format!(
            "cicada-api-ver-test-{}-{}.sock",
            std::process::id(),
            crate::contracts::now_unix_secs()
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind");

        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 256];
            let _ = conn.read(&mut buf);
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
            conn.write_all(resp.as_bytes()).expect("write");
        });

        let api = MihomoApi::new(ControllerEndpoint::UnixSocket {
            path: sock.clone(),
            secret: String::new(),
        });
        assert!(api.version().is_err());

        server.join().expect("join");
        let _ = std::fs::remove_file(&sock);
    }
}
