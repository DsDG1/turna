//! OS Keyring HTTPS token storage & secret redaction for Git remotes.
//!
//! Stores tokens securely in Windows Credential Manager / macOS Keychain / Linux Secret Service
//! via the `keyring` crate, keyed by normalized HTTP(S) origin (`https://host[:port]`).

const KEYRING_SERVICE: &str = "turna-course-editor-git";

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
        .map_err(|e| format!("写入系统凭据库失败：{e}"))
}

/// Read an HTTPS access token from the OS Keyring for the origin of `remote_url`.
pub fn load_https_token(remote_url: &str) -> Result<Option<String>, String> {
    let Some(origin) = normalize_http_origin(remote_url) else {
        return Ok(None);
    };
    let entry = keyring::Entry::new(KEYRING_SERVICE, &origin)
        .map_err(|e| format!("初始化系统凭据库失败：{e}"))?;
    match entry.get_password() {
        Ok(tok) if !tok.trim().is_empty() => Ok(Some(tok)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("读取系统凭据库失败：{e}")),
    }
}

/// Delete a stored HTTPS access token from the OS Keyring.
pub fn delete_https_token(remote_url: &str) -> Result<(), String> {
    let Some(origin) = normalize_http_origin(remote_url) else {
        return Ok(());
    };
    let entry = keyring::Entry::new(KEYRING_SERVICE, &origin)
        .map_err(|e| format!("初始化系统凭据库失败：{e}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("删除系统凭据失败：{e}")),
    }
}

/// Build the git `-c` argument value:
/// `http.<origin>.extraheader=Authorization: Bearer <token>`.
pub fn build_http_extraheader_config(remote_url: &str, token: &str) -> Option<String> {
    let tok = token.trim();
    if tok.is_empty() {
        return None;
    }
    let origin = normalize_http_origin(remote_url)?;
    Some(format!(
        "http.{origin}.extraheader=Authorization: Bearer {tok}"
    ))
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
