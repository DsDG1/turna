//! Lightweight LAN Smart HTTP Git server (`git http-backend` bridge over Tokio TCP).
//!
//! Mirrors `tool/gui/src/dialogs/git_library/lan_share.py`:
//! - Binds `0.0.0.0` or `127.0.0.1` with automatic port retry (up to 10 attempts)
//! - Optional Bearer/Basic Access Token auth, read-only mode (blocks `git-receive-pack`),
//!   IP allowlist, and active peer heartbeat tracking (60s TTL).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub struct LanShareConfig {
    pub repo_dir: PathBuf,
    pub bind_addr: String,
    pub port: u16,
    pub access_token: String,
    pub read_only: bool,
    pub allowed_ips: Vec<String>,
}

impl Default for LanShareConfig {
    fn default() -> Self {
        Self {
            repo_dir: PathBuf::new(),
            bind_addr: "127.0.0.1".to_string(),
            port: 8765,
            access_token: String::new(),
            read_only: false,
            allowed_ips: Vec::new(),
        }
    }
}

pub struct LanShareHandle {
    pub bound_addr: SocketAddr,
    pub peers: Arc<Mutex<HashMap<String, Instant>>>,
    pub logs: Arc<Mutex<Vec<String>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl LanShareHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }

    pub fn active_peers(&self) -> Vec<String> {
        let now = Instant::now();
        let Ok(mut guard) = self.peers.lock() else {
            return Vec::new();
        };
        guard.retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(60));
        guard.keys().cloned().collect()
    }

    pub fn recent_logs(&self) -> Vec<String> {
        self.logs.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

/// Start the LAN Git Smart HTTP server with up to 10 automatic port retries.
pub async fn start_lan_share(cfg: LanShareConfig) -> Result<LanShareHandle, String> {
    let mut listener = None;
    let mut last_err = String::new();
    for offset in 0..10u16 {
        let port = cfg.port.saturating_add(offset);
        let addr_str = format!("{}:{port}", cfg.bind_addr.trim());
        match TcpListener::bind(&addr_str).await {
            Ok(l) => {
                listener = Some(l);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let listener = listener.ok_or_else(|| format!("绑定端口失败（已重试 10 次）: {last_err}"))?;
    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;

    let peers = Arc::new(Mutex::new(HashMap::new()));
    let logs = Arc::new(Mutex::new(vec![format!(
        "LAN Git Smart HTTP 已监听 http://{bound_addr}"
    )]));
    let (tx, mut rx) = oneshot::channel::<()>();

    let peers_bg = Arc::clone(&peers);
    let logs_bg = Arc::clone(&logs);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut rx => break,
                accepted = listener.accept() => {
                    if let Ok((stream, peer_addr)) = accepted {
                        let cfg_c = cfg.clone();
                        let peers_c = Arc::clone(&peers_bg);
                        let logs_c = Arc::clone(&logs_bg);
                        tokio::spawn(async move {
                            handle_connection(stream, peer_addr, cfg_c, peers_c, logs_c).await;
                        });
                    }
                }
            }
        }
    });

    Ok(LanShareHandle {
        bound_addr,
        peers,
        logs,
        shutdown_tx: Some(tx),
    })
}

/// Enumerate best-effort local LAN IPv4 addresses for sharing URLs.
pub fn get_local_ips() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        }
    }
    if !ips.iter().any(|x| x == "127.0.0.1") {
        ips.push("127.0.0.1".to_string());
    }
    ips
}

/// Read full HTTP request headers and body (supporting both `Content-Length` and `Transfer-Encoding: chunked`).
async fn read_full_http_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    const MAX_BODY_BYTES: usize = 64 * 1024 * 1024; // 64 MiB packfile limit
    let mut raw = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if raw.len() > 128 * 1024 {
            return None;
        }
    };

    let header_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut body_buf = raw[header_end + 4..].to_vec();

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for line in header_str.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vl = v.trim();
            if kl == "content-length" {
                content_length = vl.parse::<usize>().ok();
            } else if kl == "transfer-encoding" && vl.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
        }
    }

    if is_chunked {
        // Read until terminating `0\r\n\r\n` and decode chunks
        loop {
            if let Some(decoded) = try_decode_chunked(&body_buf) {
                return Some((header_str, decoded));
            }
            if body_buf.len() >= MAX_BODY_BYTES {
                return None;
            }
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            body_buf.extend_from_slice(&chunk[..n]);
        }
        let decoded = try_decode_chunked(&body_buf).unwrap_or(body_buf);
        Some((header_str, decoded))
    } else if let Some(expected) = content_length {
        let target = expected.min(MAX_BODY_BYTES);
        while body_buf.len() < target {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            body_buf.extend_from_slice(&chunk[..n]);
        }
        body_buf.truncate(target);
        Some((header_str, body_buf))
    } else {
        Some((header_str, body_buf))
    }
}

fn try_decode_chunked(buf: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = buf[pos..].windows(2).position(|w| w == b"\r\n")?;
        let size_str = std::str::from_utf8(&buf[pos..pos + line_end]).ok()?.trim();
        let size_hex = size_str.split(';').next().unwrap_or(size_str).trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        pos += line_end + 2;
        if size == 0 {
            if buf.len() >= pos + 2 {
                return Some(out);
            }
            return None;
        }
        if buf.len() < pos + size + 2 {
            return None;
        }
        out.extend_from_slice(&buf[pos..pos + size]);
        pos += size + 2; // skip trailing \r\n
    }
}

/// Format `git http-backend` CGI output into a valid HTTP/1.1 response, honoring any `Status:` header.
fn format_cgi_http_response(cgi_stdout: &[u8]) -> Vec<u8> {
    let sep_pos = cgi_stdout
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| (p, 4))
        .or_else(|| cgi_stdout.windows(2).position(|w| w == b"\n\n").map(|p| (p, 2)));
    let Some((hdr_end, sep_len)) = sep_pos else {
        let mut resp = b"HTTP/1.1 200 OK\r\n".to_vec();
        resp.extend_from_slice(cgi_stdout);
        return resp;
    };
    let hdr_str = String::from_utf8_lossy(&cgi_stdout[..hdr_end]);
    let body = &cgi_stdout[hdr_end + sep_len..];
    let mut status_line = "200 OK".to_string();
    let mut filtered_headers = String::new();
    for line in hdr_str.lines() {
        if let Some(rest) = line.strip_prefix("Status:").or_else(|| line.strip_prefix("status:")) {
            status_line = rest.trim().to_string();
        } else if !line.trim().is_empty() {
            filtered_headers.push_str(line.trim_end());
            filtered_headers.push_str("\r\n");
        }
    }
    let mut out = format!("HTTP/1.1 {status_line}\r\n{filtered_headers}\r\n").into_bytes();
    out.extend_from_slice(body);
    out
}

async fn handle_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    cfg: LanShareConfig,
    peers: Arc<Mutex<HashMap<String, Instant>>>,
    logs: Arc<Mutex<Vec<String>>>,
) {
    let ip = peer_addr.ip().to_string();
    if !cfg.allowed_ips.is_empty() && !cfg.allowed_ips.iter().any(|a| a.trim() == ip) {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden")
            .await;
        return;
    }

    if let Ok(mut g) = peers.lock() {
        g.insert(ip.clone(), Instant::now());
    }

    let Some((header_str, body)) = read_full_http_request(&mut stream).await else {
        return;
    };

    let mut lines = header_str.lines();
    let first_line = lines.next().unwrap_or("");
    let parts: Vec<&str> = first_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let target = parts[1];
    let (path_info, query_string) = target.split_once('?').unwrap_or((target, ""));

    // Auth token check if configured
    if !cfg.access_token.trim().is_empty() {
        let expected = cfg.access_token.trim();
        let authorized = header_str.lines().any(|l| {
            let lower = l.to_lowercase();
            (lower.starts_with("authorization:") && l.contains(expected))
                || (lower.starts_with("x-turna-token:") && l.contains(expected))
        });
        if !authorized {
            let _ = stream
                .write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"TurnaGit\"\r\nContent-Length: 12\r\n\r\nUnauthorized")
                .await;
            return;
        }
    }

    // Read-only guard
    if cfg.read_only && (path_info.contains("git-receive-pack") || query_string.contains("git-receive-pack")) {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 16\r\n\r\nRead-only server")
            .await;
        return;
    }

    let content_type = header_str
        .lines()
        .find_map(|l| l.strip_prefix("Content-Type:").or_else(|| l.strip_prefix("content-type:")))
        .unwrap_or("")
        .trim()
        .to_string();

    let mut cmd = Command::new("git");
    cmd.arg("http-backend")
        .env("GIT_PROJECT_ROOT", &cfg.repo_dir)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path_info)
        .env("QUERY_STRING", query_string)
        .env("CONTENT_TYPE", &content_type)
        .env("CONTENT_LENGTH", body.len().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Ok(mut child) = cmd.spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&body).await;
        }
        if let Ok(out) = child.wait_with_output().await {
            if let Ok(mut lg) = logs.lock() {
                lg.push(format!("{ip} {method} {target} -> {} bytes", out.stdout.len()));
                if lg.len() > 100 {
                    lg.remove(0);
                }
            }
            let http_resp = format_cgi_http_response(&out.stdout);
            let _ = stream.write_all(&http_resp).await;
            return;
        }
    }

    let _ = stream
        .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 21\r\n\r\ngit http-backend fail")
        .await;
}
