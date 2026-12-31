#[cfg(unix)]
use std::io::{BufRead, BufReader};
use std::io::{Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(unix)]
use crate::contracts::contains_ignore_ascii_case;

use tungstenite::client::IntoClientRequest;
use tungstenite::http::header::{AUTHORIZATION, HOST};
use tungstenite::http::HeaderValue;
use tungstenite::WebSocket;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControllerEndpoint {
    Http {
        host: String,
        port: u16,
        secret: String,
    },
    #[cfg(unix)]
    UnixSocket { path: PathBuf, secret: String },
}

impl ControllerEndpoint {
    pub fn display_label(&self) -> String {
        match self {
            Self::Http { host, port, .. } => format!("{host}:{port}"),
            #[cfg(unix)]
            Self::UnixSocket { path, .. } => path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string()),
        }
    }

    pub fn secret(&self) -> &str {
        match self {
            Self::Http { secret, .. } => secret,
            #[cfg(unix)]
            Self::UnixSocket { secret, .. } => secret,
        }
    }

    pub fn parse_override(raw: &str, secret: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        #[cfg(unix)]
        if trimmed.starts_with('/') || trimmed.starts_with("unix://") {
            let p = trimmed.strip_prefix("unix://").unwrap_or(trimmed);
            return Some(Self::UnixSocket {
                path: PathBuf::from(p),
                secret: secret.to_string(),
            });
        }
        let cleaned = trimmed
            .strip_prefix("http://")
            .or_else(|| trimmed.strip_prefix("https://"))
            .unwrap_or(trimmed);
        let (host, port_str) = cleaned.rsplit_once(':')?;
        let port = port_str.trim_end_matches('/').parse::<u16>().ok()?;
        let host_clean = if host.is_empty() { "127.0.0.1" } else { host };
        Some(Self::Http {
            host: host_clean.to_string(),
            port,
            secret: secret.to_string(),
        })
    }

    pub fn http_request(
        &self,
        method: &str,
        path_and_query: &str,
        json_body: Option<&str>,
        timeout: Duration,
    ) -> Result<(u16, String), String> {
        match self {
            Self::Http { host, port, secret } => http_request_ureq(
                host,
                *port,
                secret,
                method,
                path_and_query,
                json_body,
                timeout,
            ),
            #[cfg(unix)]
            Self::UnixSocket { path, secret } => {
                let mut stream = UnixStream::connect(path)
                    .map_err(|e| format!("连接 Unix Socket {} 失败: {e}", path.display()))?;
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(timeout));
                raw_http_exchange(
                    &mut stream,
                    "localhost",
                    secret,
                    method,
                    path_and_query,
                    json_body,
                )
            }
        }
    }

    pub fn connect_ws(
        &self,
        path_and_query: &str,
        read_timeout: Duration,
    ) -> Result<WebSocket<WsStream>, String> {
        let ws_uri = format!("ws://localhost{path_and_query}");
        let mut req = ws_uri
            .into_client_request()
            .map_err(|e| format!("构造 WebSocket 请求失败: {e}"))?;
        if !self.secret().is_empty() {
            let val = HeaderValue::from_str(&format!("Bearer {}", self.secret()))
                .map_err(|e| format!("无效 Secret Header: {e}"))?;
            req.headers_mut().insert(AUTHORIZATION, val);
        }

        let stream = match self {
            Self::Http { host, port, .. } => {
                if let Ok(val) = HeaderValue::from_str(&format!("{host}:{port}")) {
                    req.headers_mut().insert(HOST, val);
                }
                let tcp = TcpStream::connect((host.as_str(), *port))
                    .map_err(|e| format!("连接 TCP {host}:{port} 失败: {e}"))?;
                let _ = tcp.set_read_timeout(Some(read_timeout));
                let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
                WsStream::Tcp(tcp)
            }
            #[cfg(unix)]
            Self::UnixSocket { path, .. } => {
                let unix = UnixStream::connect(path)
                    .map_err(|e| format!("连接 Unix Socket {} 失败: {e}", path.display()))?;
                let _ = unix.set_read_timeout(Some(read_timeout));
                let _ = unix.set_write_timeout(Some(Duration::from_secs(5)));
                WsStream::Unix(unix)
            }
        };

        let (ws, _resp) = tungstenite::client(req, stream)
            .map_err(|e| format!("WebSocket 握手失败 ({path_and_query}): {e}"))?;
        Ok(ws)
    }
}

pub enum WsStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl Read for WsStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            Self::Unix(s) => s.read(buf),
        }
    }
}

impl Write for WsStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            Self::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            #[cfg(unix)]
            Self::Unix(s) => s.flush(),
        }
    }
}

/// Shared pooled HTTP agent so requests reuse TLS state and TCP keep-alive connections.
pub fn shared_http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().build())
}

fn http_request_ureq(
    host: &str,
    port: u16,
    secret: &str,
    method: &str,
    path_and_query: &str,
    json_body: Option<&str>,
    timeout: Duration,
) -> Result<(u16, String), String> {
    let url = format!("http://{host}:{port}{path_and_query}");
    let mut req = shared_http_agent().request(method, &url).timeout(timeout);
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let resp_result = if let Some(body) = json_body {
        req = req.set("Content-Type", "application/json");
        req.send_string(body)
    } else {
        req.call()
    };

    match resp_result {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.into_string().unwrap_or_default();
            Ok((status, text))
        }
        Err(ureq::Error::Status(status, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            Ok((status, text))
        }
        Err(ureq::Error::Transport(e)) => Err(format!("HTTP 请求失败 ({url}): {e}")),
    }
}

#[cfg(unix)]
fn raw_http_exchange<S: Read + Write>(
    stream: &mut S,
    host_header: &str,
    secret: &str,
    method: &str,
    path_and_query: &str,
    json_body: Option<&str>,
) -> Result<(u16, String), String> {
    let body_bytes = json_body.unwrap_or("").as_bytes();
    let mut req = String::with_capacity(128 + path_and_query.len() + secret.len());
    use std::fmt::Write as _;
    let _ = write!(
        req,
        "{method} {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n"
    );
    if !secret.is_empty() {
        let _ = write!(req, "Authorization: Bearer {secret}\r\n");
    }
    if json_body.is_some() {
        let _ = write!(
            req,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body_bytes.len()
        );
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("发送请求头失败: {e}"))?;
    if !body_bytes.is_empty() {
        stream
            .write_all(body_bytes)
            .map_err(|e| format!("发送请求体失败: {e}"))?;
    }
    stream.flush().map_err(|e| format!("刷新请求失败: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::with_capacity(128);
    reader
        .read_line(&mut line)
        .map_err(|e| format!("读取响应状态行失败: {e}"))?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("无效 HTTP 响应: {}", line.trim()))?;

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取响应头失败: {e}"))?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse::<usize>().ok();
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && contains_ignore_ascii_case(val, "chunked")
            {
                is_chunked = true;
            }
        }
    }

    if status == 204 || method.eq_ignore_ascii_case("HEAD") {
        return Ok((status, String::new()));
    }

    let body = if is_chunked {
        read_chunked_body(&mut reader)?
    } else if let Some(len) = content_length {
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .map_err(|e| format!("读取响应体失败: {e}"))?;
        buf
    } else {
        let mut buf = Vec::new();
        reader
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取响应体失败: {e}"))?;
        buf
    };

    let text = String::from_utf8(body)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok((status, text))
}

#[cfg(unix)]
fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut size_line = String::with_capacity(32);
    loop {
        size_line.clear();
        let n = reader
            .read_line(&mut size_line)
            .map_err(|e| format!("读取 chunk 长度失败: {e}"))?;
        if n == 0 {
            break;
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len =
            usize::from_str_radix(hex, 16).map_err(|e| format!("无效 chunk 长度 '{hex}': {e}"))?;
        if chunk_len == 0 {
            size_line.clear();
            let _ = reader.read_line(&mut size_line);
            break;
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        reader
            .read_exact(&mut out[start..])
            .map_err(|e| format!("读取 chunk 数据失败: {e}"))?;
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    Ok(out)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn raw_http_handles_chunked_and_content_length_over_unix_socket() {
        use std::os::unix::net::UnixListener;

        let sock = std::env::temp_dir().join(format!(
            "cicada-http-test-{}-{}.sock",
            std::process::id(),
            crate::contracts::now_unix_secs()
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind unix");

        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 512];
            let _ = conn.read(&mut buf);
            let resp = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                        5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
            conn.write_all(resp.as_bytes()).expect("write resp");
        });

        let ep = ControllerEndpoint::UnixSocket {
            path: sock.clone(),
            secret: "abc".to_string(),
        };
        let (status, body) = ep
            .http_request("GET", "/version", None, Duration::from_secs(2))
            .expect("request");
        assert_eq!(status, 200);
        assert_eq!(body, "hello world");

        server.join().expect("join");
        let _ = std::fs::remove_file(&sock);
    }
}
