//! OS Keyring HTTPS token storage & secret redaction for Git remotes.
//!
//! Stores tokens securely in Windows Credential Manager / macOS Keychain / Linux Secret Service
//! via the `keyring` crate, keyed by normalized HTTP(S) origin (`https://host[:port]`), with
//! transparent fallback reads from the legacy Python GUI keyring service (`"turna.git"`,
//! account = hostname).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const KEYRING_SERVICE: &str = "turna-course-editor-git";
pub const LEGACY_PYTHON_KEYRING_SERVICE: &str = "turna.git";
const LEGACY_PREBRAND_KEYRING_SERVICE: &str = "varnamala.git";
const KEYRING_CACHE_TTL: Duration = Duration::from_secs(60);

struct TokenCacheEntry {
    value: Option<String>,
    fetched_at: Instant,
}

struct BackendStatusCacheEntry {
    status: (bool, String),
    fetched_at: Instant,
}

fn token_cache() -> &'static Mutex<HashMap<String, TokenCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, TokenCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn backend_status_cache() -> &'static Mutex<Option<BackendStatusCacheEntry>> {
    static CACHE: OnceLock<Mutex<Option<BackendStatusCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn invalidate_token_cache_for(remote_url: &str, origin: &str) {
    let target_host = extract_http_hostname(remote_url);
    if let Ok(mut g) = token_cache().lock() {
        g.remove(origin);
        if let Some(ref host) = target_host {
            g.retain(|k, _| extract_http_hostname(k).as_deref() != Some(host.as_str()));
        }
    }
    if let Ok(mut g) = backend_status_cache().lock() {
        *g = None;
    }
}

/// Extract the normalized HTTP(S) origin (`scheme://host[:port]`, stripping credentials & path).
pub fn normalize_http_origin(remote_url: &str) -> Option<String> {
    let trimmed = remote_url.trim();
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https", r)
    } else {
        let r = trimmed.strip_prefix("http://")?;
        ("http", r)
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("").trim();
    if host_port.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{host_port}"))
}

/// Extract the lowercase hostname (without port or userinfo) from an HTTP(S) remote URL.
/// Matches Python `credential_store.py:_account_for_url` (`urllib.parse.urlparse(url).hostname`).
pub fn extract_http_hostname(remote_url: &str) -> Option<String> {
    let origin = normalize_http_origin(remote_url)?;
    let host_port = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))?;
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    }
    .trim()
    .to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// Returns true if `host` is a loopback, RFC1918 private LAN, link-local, or `.local` hostname.
pub fn is_private_lan_host(host: &str) -> bool {
    let h = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    if h == "localhost" || h.ends_with(".local") {
        return true;
    }
    match h.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        Ok(IpAddr::V6(v6)) => {
            let seg0 = v6.segments()[0];
            v6.is_loopback() || (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80
        }
        Err(_) => false,
    }
}

/// Returns true if `remote_url` is a cleartext `http://` URL pointing to a private LAN / loopback host.
pub fn is_lan_http_url(remote_url: &str) -> bool {
    let Some(origin) = normalize_http_origin(remote_url) else {
        return false;
    };
    if !origin.starts_with("http://") {
        return false;
    }
    extract_http_hostname(remote_url).is_some_and(|h| is_private_lan_host(&h))
}

/// Return ordered `(service, account)` keyring lookup candidates for `remote_url`:
/// 1. Rust GUI primary service (`"turna-course-editor-git"`, normalized origin)
/// 2. Legacy Python GUI service (`"turna.git"`, lowercase hostname)
/// 3. Legacy pre-rebrand Python GUI service (`"varnamala.git"`, lowercase hostname)
pub fn keyring_lookup_candidates(remote_url: &str) -> Vec<(&'static str, String)> {
    let Some(origin) = normalize_http_origin(remote_url) else {
        return Vec::new();
    };
    let mut out = vec![(KEYRING_SERVICE, origin)];
    if let Some(host) = extract_http_hostname(remote_url) {
        out.push((LEGACY_PYTHON_KEYRING_SERVICE, host.clone()));
        out.push((LEGACY_PREBRAND_KEYRING_SERVICE, host));
    }
    out
}

/// Pure, testable token resolver across primary + legacy keyring services.
pub fn resolve_token_with_reader<F>(
    remote_url: &str,
    mut read_entry: F,
) -> Result<Option<String>, String>
where
    F: FnMut(&str, &str) -> Result<Option<String>, String>,
{
    let candidates = keyring_lookup_candidates(remote_url);
    for (idx, (service, account)) in candidates.iter().enumerate() {
        match read_entry(service, account) {
            Ok(Some(tok)) if !tok.trim().is_empty() => return Ok(Some(tok)),
            Ok(_) => continue,
            Err(e) if idx == 0 => return Err(e),
            Err(_) => continue,
        }
    }
    Ok(None)
}

/// Probe OS Keyring backend availability without writing any credential.
/// Returns `(available, human_readable_diagnostic)` for display in the Settings UI.
pub fn keyring_backend_status() -> (bool, String) {
    if let Ok(g) = backend_status_cache().lock() {
        if let Some(ref cached) = *g {
            if cached.fetched_at.elapsed() < KEYRING_CACHE_TTL {
                return cached.status.clone();
            }
        }
    }

    let backend_name = {
        #[cfg(target_os = "windows")]
        {
            "Windows Credential Manager"
        }
        #[cfg(target_os = "macos")]
        {
            "macOS Keychain"
        }
        #[cfg(target_os = "linux")]
        {
            "Secret Service (D-Bus)"
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            "OS Keyring"
        }
    };

    let status = match keyring::Entry::new(KEYRING_SERVICE, "__turna_keyring_health_probe__") {
        Err(e) => (false, format!("{backend_name} 初始化失败：{e}")),
        Ok(entry) => match entry.get_password() {
            Ok(_) | Err(keyring::Error::NoEntry) => (
                true,
                format!(
                    "{backend_name} 可用（服务: {KEYRING_SERVICE}，兼容旧版 {LEGACY_PYTHON_KEYRING_SERVICE}）"
                ),
            ),
            Err(keyring::Error::NoStorageAccess(e)) => {
                (false, format!("{backend_name} 不可访问：{e}"))
            }
            Err(keyring::Error::PlatformFailure(e)) => {
                (false, format!("{backend_name} 后端故障：{e}"))
            }
            Err(other) => (false, format!("{backend_name} 检测失败：{other}")),
        },
    };

    if let Ok(mut g) = backend_status_cache().lock() {
        *g = Some(BackendStatusCacheEntry {
            status: status.clone(),
            fetched_at: Instant::now(),
        });
    }
    status
}

/// Persist an HTTPS access token in the OS Keyring for the origin of `remote_url`.
pub fn store_https_token(remote_url: &str, token: &str) -> Result<(), String> {
    let origin = normalize_http_origin(remote_url)
        .ok_or_else(|| "仅支持为 http:// 或 https:// 远程地址保存令牌".to_string())?;
    let tok = token.trim();
    if tok.is_empty() {
        return delete_https_token(remote_url);
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, &origin)
        .map_err(|e| format!("初始化系统凭据库失败：{e}"))?;
    entry
        .set_password(tok)
        .map_err(|e| format!("写入系统凭据库失败：{e}"))?;
    invalidate_token_cache_for(remote_url, &origin);
    if let Ok(mut g) = token_cache().lock() {
        g.insert(
            origin,
            TokenCacheEntry {
                value: Some(tok.to_string()),
                fetched_at: Instant::now(),
            },
        );
    }
    Ok(())
}

/// Read an HTTPS access token from the OS Keyring for `remote_url`, falling back to the
/// legacy Python GUI keyring service (`"turna.git"`, account = hostname) when the primary
/// `"turna-course-editor-git"` service has no entry.
pub fn load_https_token(remote_url: &str) -> Result<Option<String>, String> {
    let Some(origin) = normalize_http_origin(remote_url) else {
        return Ok(None);
    };
    if let Ok(g) = token_cache().lock() {
        if let Some(entry) = g.get(&origin) {
            if entry.fetched_at.elapsed() < KEYRING_CACHE_TTL {
                return Ok(entry.value.clone());
            }
        }
    }

    let resolved = resolve_token_with_reader(remote_url, |service, account| {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| format!("初始化系统凭据库失败：{e}"))?;
        match entry.get_password() {
            Ok(tok) if !tok.trim().is_empty() => Ok(Some(tok)),
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("读取系统凭据库失败：{e}")),
        }
    })?;

    if let Ok(mut g) = token_cache().lock() {
        g.insert(
            origin,
            TokenCacheEntry {
                value: resolved.clone(),
                fetched_at: Instant::now(),
            },
        );
    }
    Ok(resolved)
}

/// Delete a stored HTTPS access token from the OS Keyring (and best-effort clean legacy Python entry).
pub fn delete_https_token(remote_url: &str) -> Result<(), String> {
    let Some(origin) = normalize_http_origin(remote_url) else {
        return Ok(());
    };
    let entry = keyring::Entry::new(KEYRING_SERVICE, &origin)
        .map_err(|e| format!("初始化系统凭据库失败：{e}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(e) => return Err(format!("删除系统凭据失败：{e}")),
    }
    if let Some(host) = extract_http_hostname(remote_url) {
        for legacy_service in [
            LEGACY_PYTHON_KEYRING_SERVICE,
            LEGACY_PREBRAND_KEYRING_SERVICE,
        ] {
            if let Ok(legacy_entry) = keyring::Entry::new(legacy_service, &host) {
                let _ = legacy_entry.delete_credential();
            }
        }
    }
    invalidate_token_cache_for(remote_url, &origin);
    Ok(())
}

/// Build the git `-c` argument value:
/// `http.<origin>.extraheader=Authorization: Bearer <token>`.
///
/// Restricts injection strictly to `https://` unless `allow_http` is `true`
/// (used for trusted LAN Smart HTTP endpoints).
pub fn build_http_extraheader_config_with_lan(
    remote_url: &str,
    token: &str,
    allow_http: bool,
) -> Option<String> {
    let tok = token.trim();
    if tok.is_empty() {
        return None;
    }
    let origin = normalize_http_origin(remote_url)?;
    if origin.starts_with("http://") && !allow_http {
        return None;
    }
    Some(format!(
        "http.{origin}.extraheader=Authorization: Bearer {tok}"
    ))
}

/// Build the git `-c` argument value for `https://` remotes only (never leaks Bearer tokens
/// over cleartext `http://` by default; see [`build_http_extraheader_config_with_lan`] for LAN HTTP).
pub fn build_http_extraheader_config(remote_url: &str, token: &str) -> Option<String> {
    build_http_extraheader_config_with_lan(remote_url, token, false)
}

/// Redact inline URL credentials (`https://user:pass@host`) and any explicit secret values or
/// `Authorization:` headers from command lines and error logs.
pub fn redact_secrets(input: &str, extra_secrets: &[&str]) -> String {
    let mut out = input.to_string();
    for secret in extra_secrets {
        let s = secret.trim();
        if s.len() >= 4 {
            out = out.replace(s, "***");
        }
    }
    // Redact `Authorization: Bearer ...` / `Basic ...`
    for prefix in ["Authorization: Bearer ", "Authorization: Basic "] {
        let mut cursor = 0;
        while let Some(pos) = out[cursor..].find(prefix) {
            let abs = cursor + pos + prefix.len();
            let end = out[abs..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '\n')
                .map(|rel| abs + rel)
                .unwrap_or(out.len());
            out.replace_range(abs..end, "***");
            cursor = abs + 3;
        }
    }
    // Redact inline `scheme://user:pass@host`
    for scheme in ["https://", "http://"] {
        let mut cursor = 0;
        while let Some(pos) = out[cursor..].find(scheme) {
            let start = cursor + pos + scheme.len();
            let rest = &out[start..];
            let seg_end = rest
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .unwrap_or(rest.len());
            let segment = &rest[..seg_end];
            if let Some(at_rel) = segment.find('@') {
                let slash_rel = segment.find('/').unwrap_or(usize::MAX);
                if at_rel < slash_rel {
                    out.replace_range(start..start + at_rel, "***");
                    cursor = start + 4;
                    continue;
                }
            }
            cursor = start;
        }
    }
    out
}
