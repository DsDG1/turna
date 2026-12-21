//! Lightweight LAN Smart HTTP Git server (`git http-backend` bridge over Tokio TCP).
//!
//! Mirrors the retired Python editor:
//! - Binds `0.0.0.0` or `127.0.0.1` with automatic port retry (up to 10 attempts)
//! - Exact constant-time Bearer / Base64 Basic / `X-Turna-Token` authentication
//! - Full writable `git push` support (`REMOTE_USER` + `-c http.receivepack=true` +
//!   `-c receive.denyCurrentBranch=updateInstead`) or strict read-only mode
//! - IP allowlist, 120s CGI timeout, `Drop` cleanup, active peer heartbeat tracking (60s TTL),
//!   and offline LAN IP discovery.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::oneshot;

const CGI_TIMEOUT_SECS: u64 = 120;

#[derive(Debug, Clone)]
pub struct LanShareConfig {
    pub repo_dir: PathBuf,
    pub bind_addr: String,
    pub port: u16,
    pub access_token: String,
    pub read_only: bool,
    pub allowed_ips: Vec<String>,
    pub git_bin: String,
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
            git_bin: "git".to_string(),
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
        let mut keys: Vec<String> = guard.keys().cloned().collect();
        keys.sort();
        keys
    }

    pub fn recent_logs(&self) -> Vec<String> {
        self.logs.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl Drop for LanShareHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the LAN Git Smart HTTP server with up to 10 automatic port retries.
pub async fn start_lan_share(cfg: LanShareConfig) -> Result<LanShareHandle, String> {
    if !cfg.repo_dir.is_dir() {
        return Err(format!("共享仓库目录不存在：{}", cfg.repo_dir.display()));
    }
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
        "LAN Git Smart HTTP 已监听 http://{bound_addr} ({})",
        if cfg.read_only { "只读" } else { "可读写" }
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

/// Enumerate local LAN IPv4 addresses (including offline private-LAN & hostname DNS fallbacks).
pub fn get_local_ips() -> Vec<String> {
    let mut ips = Vec::new();
    let mut push_unique = |ip: String| {
        if !ip.is_empty() && !ips.contains(&ip) {
            ips.push(ip);
        }
    };

    // 1. UDP routing probes (never sends packets; works offline on private LAN gateways too)
    for probe in [
        "8.8.8.8:80",
        "192.168.1.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
    ] {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(probe).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    if let IpAddr::V4(v4) = addr.ip() {
                        if !v4.is_unspecified() && !v4.is_loopback() {
                            push_unique(v4.to_string());
                        }
                    }
                }
            }
        }
    }

    // 2. Hostname DNS lookup fallback (works in offline/air-gapped LAN)
    if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        let host = host.trim();
        if !host.is_empty() {
            if let Ok(addrs) = (host, 0u16).to_socket_addrs() {
                for sa in addrs {
                    if let IpAddr::V4(v4) = sa.ip() {
                        if !v4.is_unspecified() && !v4.is_loopback() {
                            push_unique(v4.to_string());
                        }
                    }
                }
            }
        }
    }

    push_unique("127.0.0.1".to_string());
    ips
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Strictly verify `Authorization: Bearer <tok>`, `Authorization: Basic base64(user:tok)`,
/// or `X-Turna-Token: <tok>` against `expected` without substring bypass.
pub fn verify_lan_auth_headers(header_str: &str, expected: &str) -> bool {
    let expected = expected.trim();
    if expected.is_empty() {
        return true;
    }
    for line in header_str.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let key = name.trim();
        let val = value.trim();
        if key.eq_ignore_ascii_case("x-turna-token") && ct_eq(val, expected) {
            return true;
        }
        if key.eq_ignore_ascii_case("authorization") {
            let mut parts = val.splitn(2, ' ');
            let scheme = parts.next().unwrap_or("").trim();
            let cred = parts.next().unwrap_or("").trim();
            if scheme.eq_ignore_ascii_case("bearer") && ct_eq(cred, expected) {
                return true;
            }
            if scheme.eq_ignore_ascii_case("basic") {
                if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(cred) {
                    if let Ok(text) = std::str::from_utf8(&decoded) {
                        if let Some((user, pass)) = text.split_once(':') {
                            if ct_eq(pass, expected) || ct_eq(user, expected) {
                                return true;
                            }
                        } else if ct_eq(text, expected) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Read full HTTP request headers and body (supporting both `Content-Length` and `Transfer-Encoding: chunked`).
enum HttpRequestRead {
    Complete(String, Vec<u8>),
    BadRequest(&'static str),
    Closed,
}

/// Incremental O(N) HTTP/1.1 `Transfer-Encoding: chunked` state machine.
enum ChunkState {
    ReadSize,
    ReadData { remaining: usize },
    ReadDataCrlf,
    ReadTrailer,
    Done,
}

enum ChunkStep {
    NeedMore,
    Complete,
    Invalid(&'static str),
}

struct ChunkedDecoder {
    state: ChunkState,
    cursor: usize,
    out: Vec<u8>,
    max_bytes: usize,
}

impl ChunkedDecoder {
    fn new(max_bytes: usize) -> Self {
        Self {
            state: ChunkState::ReadSize,
            cursor: 0,
            out: Vec::new(),
            max_bytes,
        }
    }

    fn advance(&mut self, buf: &mut Vec<u8>) -> ChunkStep {
        loop {
            match self.state {
                ChunkState::ReadSize => {
                    let avail = &buf[self.cursor..];
                    let Some(rel) = avail.windows(2).position(|w| w == b"\r\n") else {
                        if avail.len() > 8192 {
                            return ChunkStep::Invalid("Invalid chunk size line");
                        }
                        self.compact(buf);
                        return ChunkStep::NeedMore;
                    };
                    let Ok(size_str) = std::str::from_utf8(&avail[..rel]) else {
                        return ChunkStep::Invalid("Invalid UTF-8 in chunk size");
                    };
                    let size_hex = size_str.trim().split(';').next().unwrap_or("").trim();
                    let Ok(size) = usize::from_str_radix(size_hex, 16) else {
                        return ChunkStep::Invalid("Invalid chunk size hex");
                    };
                    self.cursor += rel + 2;
                    if size == 0 {
                        self.state = ChunkState::ReadTrailer;
                    } else {
                        if self.out.len().saturating_add(size) > self.max_bytes {
                            return ChunkStep::Invalid("Chunked body too large");
                        }
                        self.state = ChunkState::ReadData { remaining: size };
                    }
                }
                ChunkState::ReadData { mut remaining } => {
                    let avail = buf.len() - self.cursor;
                    if avail == 0 {
                        self.compact(buf);
                        return ChunkStep::NeedMore;
                    }
                    let take = avail.min(remaining);
                    self.out
                        .extend_from_slice(&buf[self.cursor..self.cursor + take]);
                    self.cursor += take;
                    remaining -= take;
                    if remaining == 0 {
                        self.state = ChunkState::ReadDataCrlf;
                    } else {
                        self.state = ChunkState::ReadData { remaining };
                        self.compact(buf);
                        return ChunkStep::NeedMore;
                    }
                }
                ChunkState::ReadDataCrlf => {
                    let avail = buf.len() - self.cursor;
                    if avail < 2 {
                        self.compact(buf);
                        return ChunkStep::NeedMore;
                    }
                    if &buf[self.cursor..self.cursor + 2] != b"\r\n" {
                        return ChunkStep::Invalid("Missing CRLF after chunk payload");
                    }
                    self.cursor += 2;
                    self.state = ChunkState::ReadSize;
                }
                ChunkState::ReadTrailer => {
                    let avail = &buf[self.cursor..];
                    if avail.len() < 2 {
                        self.compact(buf);
                        return ChunkStep::NeedMore;
                    }
                    if &avail[..2] == b"\r\n" {
                        self.cursor += 2;
                        self.state = ChunkState::Done;
                        return ChunkStep::Complete;
                    }
                    if let Some(rel) = avail.windows(4).position(|w| w == b"\r\n\r\n") {
                        self.cursor += rel + 4;
                        self.state = ChunkState::Done;
                        return ChunkStep::Complete;
                    }
                    if avail.len() > 16 * 1024 {
                        return ChunkStep::Invalid("Chunk trailer too large");
                    }
                    self.compact(buf);
                    return ChunkStep::NeedMore;
                }
                ChunkState::Done => return ChunkStep::Complete,
            }
        }
    }

    fn compact(&mut self, buf: &mut Vec<u8>) {
        if self.cursor == 0 {
            return;
        }
        if self.cursor >= buf.len() {
            buf.clear();
            self.cursor = 0;
        } else if self.cursor >= 4096 && self.cursor * 2 >= buf.len() {
            buf.drain(..self.cursor);
            self.cursor = 0;
        }
    }
}

/// Read full HTTP request headers and body (supporting both `Content-Length` and `Transfer-Encoding: chunked`).
async fn read_full_http_request(stream: &mut TcpStream) -> HttpRequestRead {
    const MAX_BODY_BYTES: usize = 64 * 1024 * 1024; // 64 MiB packfile limit
    let mut raw = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    let mut scanned_offset = 0usize;
    let header_end = loop {
        let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_secs(30), stream.read(&mut chunk)).await
        else {
            return HttpRequestRead::Closed;
        };
        if n == 0 {
            return HttpRequestRead::Closed;
        }
        raw.extend_from_slice(&chunk[..n]);
        let search_start = scanned_offset.saturating_sub(3);
        if let Some(rel) = raw[search_start..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
        {
            break search_start + rel;
        }
        scanned_offset = raw.len();
        if raw.len() > 128 * 1024 {
            return HttpRequestRead::BadRequest("Request headers too large");
        }
    };

    let header_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut body_buf = raw[header_end + 4..].to_vec();

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut expects_continue = false;
    for line in header_str.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim();
            let vl = v.trim();
            if kl.eq_ignore_ascii_case("content-length") {
                content_length = vl.parse::<usize>().ok();
            } else if kl.eq_ignore_ascii_case("transfer-encoding")
                && vl.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            } else if kl.eq_ignore_ascii_case("expect")
                && vl.to_ascii_lowercase().contains("100-continue")
            {
                expects_continue = true;
            }
        }
    }

    if expects_continue && body_buf.is_empty() {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
    }

    if is_chunked {
        let mut decoder = ChunkedDecoder::new(MAX_BODY_BYTES);
        loop {
            match decoder.advance(&mut body_buf) {
                ChunkStep::Complete => return HttpRequestRead::Complete(header_str, decoder.out),
                ChunkStep::Invalid(msg) => return HttpRequestRead::BadRequest(msg),
                ChunkStep::NeedMore => {}
            }
            let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(30), stream.read(&mut chunk)).await
            else {
                return HttpRequestRead::Closed;
            };
            if n == 0 {
                return HttpRequestRead::BadRequest(
                    "Truncated or invalid chunked transfer encoding",
                );
            }
            body_buf.extend_from_slice(&chunk[..n]);
        }
    } else if let Some(expected) = content_length {
        let target = expected.min(MAX_BODY_BYTES);
        while body_buf.len() < target {
            let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(30), stream.read(&mut chunk)).await
            else {
                return HttpRequestRead::Closed;
            };
            if n == 0 {
                break;
            }
            body_buf.extend_from_slice(&chunk[..n]);
        }
        body_buf.truncate(target);
        HttpRequestRead::Complete(header_str, body_buf)
    } else {
        HttpRequestRead::Complete(header_str, body_buf)
    }
}

/// Format `git http-backend` CGI output into a valid HTTP/1.1 response, honoring any `Status:` header.
fn format_cgi_http_response(cgi_stdout: &[u8]) -> Vec<u8> {
    let sep_pos = cgi_stdout
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| (p, 4))
        .or_else(|| {
            cgi_stdout
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|p| (p, 2))
        });
    let Some((hdr_end, sep_len)) = sep_pos else {
        let mut resp = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        resp.extend_from_slice(cgi_stdout);
        return resp;
    };
    let hdr_str = String::from_utf8_lossy(&cgi_stdout[..hdr_end]);
    let body = &cgi_stdout[hdr_end + sep_len..];
    let mut status_line = "200 OK".to_string();
    let mut filtered_headers = String::new();
    let mut has_content_len = false;
    for line in hdr_str.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("status") {
                status_line = v.trim().to_string();
            } else {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    has_content_len = true;
                }
                filtered_headers.push_str(line.trim_end());
                filtered_headers.push_str("\r\n");
            }
        }
    }
    if !has_content_len {
        filtered_headers.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    filtered_headers.push_str("Connection: close\r\n");
    let mut out = format!("HTTP/1.1 {status_line}\r\n{filtered_headers}\r\n").into_bytes();
    out.extend_from_slice(body);
    out
}

fn push_log(logs: &Arc<Mutex<Vec<String>>>, entry: String) {
    if let Ok(mut lg) = logs.lock() {
        let now = chrono::Local::now().format("%H:%M:%S");
        lg.push(format!("[{now}] {entry}"));
        while lg.len() > 100 {
            lg.remove(0);
        }
    }
}

async fn write_and_close(stream: &mut TcpStream, bytes: &[u8]) {
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
    // Drain any unread client bytes briefly so closing the socket on Windows
    // does not emit a TCP RST that discards the response we just sent.
    let mut drain = [0u8; 512];
    let _ = tokio::time::timeout(Duration::from_millis(100), async {
        while let Ok(n) = stream.read(&mut drain).await {
            if n == 0 {
                break;
            }
        }
    })
    .await;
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
        push_log(&logs, format!("{ip} 403 Forbidden - IP not allowed"));
        write_and_close(
            &mut stream,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden",
        )
        .await;
        return;
    }

    let (header_str, body) = match read_full_http_request(&mut stream).await {
        HttpRequestRead::Complete(h, b) => (h, b),
        HttpRequestRead::BadRequest(msg) => {
            push_log(&logs, format!("{ip} 400 Bad Request - {msg}"));
            write_and_close(
                &mut stream,
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 11\r\nConnection: close\r\n\r\nBad Request",
            )
            .await;
            return;
        }
        HttpRequestRead::Closed => return,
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

    // Strict auth verification (Basic Base64 / Bearer / X-Turna-Token)
    if !verify_lan_auth_headers(&header_str, &cfg.access_token) {
        push_log(&logs, format!("{ip} 401 Unauthorized - {method} {target}"));
        write_and_close(
            &mut stream,
            b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"TurnaGit\"\r\nContent-Length: 12\r\nConnection: close\r\n\r\nUnauthorized",
        )
        .await;
        return;
    }

    // Record active peer ONLY after authentication succeeds
    if let Ok(mut g) = peers.lock() {
        g.insert(ip.clone(), Instant::now());
    }

    // Read-only guard
    if cfg.read_only
        && (path_info.contains("git-receive-pack") || query_string.contains("git-receive-pack"))
    {
        push_log(
            &logs,
            format!("{ip} 403 Forbidden - read-only push rejected ({method} {target})"),
        );
        write_and_close(
            &mut stream,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 16\r\nConnection: close\r\n\r\nRead-only server",
        )
        .await;
        return;
    }

    let content_type = header_str
        .lines()
        .skip(1)
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-type")
                .then(|| v.trim().to_string())
        })
        .unwrap_or_default();

    let git_bin = if cfg.git_bin.trim().is_empty() {
        "git"
    } else {
        cfg.git_bin.trim()
    };

    let mut cmd = Command::new(git_bin);
    cmd.kill_on_drop(true);
    if !cfg.read_only {
        cmd.args([
            "-c",
            "http.receivepack=true",
            "-c",
            "receive.denyCurrentBranch=updateInstead",
        ]);
    }
    cmd.arg("http-backend")
        .env("GIT_PROJECT_ROOT", &cfg.repo_dir)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path_info)
        .env("QUERY_STRING", query_string)
        .env("CONTENT_TYPE", &content_type)
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("REMOTE_ADDR", &ip)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if !cfg.read_only {
        cmd.env("REMOTE_USER", "turna-lan");
    }

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match cmd.spawn() {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&body).await;
                drop(stdin);
            }
            let wait_res = tokio::time::timeout(
                Duration::from_secs(CGI_TIMEOUT_SECS),
                child.wait_with_output(),
            )
            .await;
            match wait_res {
                Ok(Ok(out)) => {
                    let stderr_raw = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if !stderr_raw.is_empty() || !out.status.success() {
                        let snippet: String = stderr_raw.chars().take(240).collect();
                        let safe_err =
                            crate::credentials::redact_secrets(&snippet, &[&cfg.access_token]);
                        push_log(
                            &logs,
                            format!(
                                "{ip} {method} {target} -> git http-backend stderr (exit {:?}): {safe_err}",
                                out.status.code()
                            ),
                        );
                    } else {
                        push_log(
                            &logs,
                            format!("{ip} {method} {target} -> {} bytes", out.stdout.len()),
                        );
                    }
                    let http_resp = format_cgi_http_response(&out.stdout);
                    write_and_close(&mut stream, &http_resp).await;
                    return;
                }
                Err(_) => {
                    push_log(
                        &logs,
                        format!(
                            "{ip} 504 Gateway Timeout - git http-backend timeout ({method} {target})"
                        ),
                    );
                    write_and_close(
                        &mut stream,
                        b"HTTP/1.1 504 Gateway Timeout\r\nContent-Length: 23\r\nConnection: close\r\n\r\ngit http-backend timeout",
                    )
                    .await;
                    return;
                }
                Ok(Err(e)) => {
                    push_log(
                        &logs,
                        format!(
                            "{ip} 500 Internal Server Error - git http-backend wait failed ({method} {target}): {e}"
                        ),
                    );
                }
            }
        }
        Err(e) => {
            push_log(
                &logs,
                format!(
                    "{ip} 500 Internal Server Error - git http-backend spawn failed ({method} {target}): {e}"
                ),
            );
        }
    }

    write_and_close(
        &mut stream,
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 21\r\nConnection: close\r\n\r\ngit http-backend fail",
    )
    .await;
}
