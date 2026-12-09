//! Expanded parity tests for `turna-git`.

use turna_git::*;

#[test]
fn normalize_http_origin_strips_credentials_and_path() {
    assert_eq!(
        normalize_http_origin("https://alice:secret@github.com/org/repo.git").as_deref(),
        Some("https://github.com")
    );
    assert_eq!(
        normalize_http_origin("http://192.168.1.5:8765/course.git").as_deref(),
        Some("http://192.168.1.5:8765")
    );
    assert_eq!(normalize_http_origin("git@github.com:org/repo.git"), None);
}

#[test]
fn build_http_extraheader_uses_bearer_and_never_embeds_url() {
    let cfg = build_http_extraheader_config("https://github.com/user/repo.git", "tok_123").unwrap();
    assert_eq!(
        cfg,
        "http.https://github.com.extraheader=Authorization: Bearer tok_123"
    );
}

#[test]
fn redact_secrets_and_urls_scrub_tokens_and_passwords() {
    let s = redact_secrets("fatal: Authorization: Bearer super_secret_999 failed", &["super_secret_999"]);
    assert!(!s.contains("super_secret_999"));
    assert!(s.contains("***"));

    let u = redact_url_secrets("https://bob:my_pass@git.example.com/team/repo.git");
    assert!(!u.contains("my_pass"));
    assert!(u.contains("git.example.com"));
}

#[test]
fn lan_auth_accepts_basic_bearer_and_custom_header_rejects_wrong() {
    use base64::Engine as _;
    let tok = "turna-secret-42";
    let basic_pw = base64::engine::general_purpose::STANDARD.encode(format!("user:{tok}"));
    let basic_user = base64::engine::general_purpose::STANDARD.encode(format!("{tok}:"));

    assert!(verify_lan_auth_headers(
        &format!("GET /info/refs HTTP/1.1\r\nAuthorization: Bearer {tok}\r\n"),
        tok
    ));
    assert!(verify_lan_auth_headers(
        &format!("GET /info/refs HTTP/1.1\r\nAuthorization: Basic {basic_pw}\r\n"),
        tok
    ));
    assert!(verify_lan_auth_headers(
        &format!("GET /info/refs HTTP/1.1\r\nAuthorization: Basic {basic_user}\r\n"),
        tok
    ));
    assert!(verify_lan_auth_headers(
        &format!("GET /info/refs HTTP/1.1\r\nX-Turna-Token: {tok}\r\n"),
        tok
    ));
    assert!(!verify_lan_auth_headers(
        "GET /info/refs HTTP/1.1\r\nAuthorization: Bearer wrong\r\n",
        tok
    ));
    assert!(!verify_lan_auth_headers(
        "GET /info/refs HTTP/1.1\r\nHost: localhost\r\n",
        tok
    ));
    // Empty configured token allows open LAN access
    assert!(verify_lan_auth_headers(
        "GET /info/refs HTTP/1.1\r\nHost: localhost\r\n",
        ""
    ));
}

#[test]
fn memo_entry_deserializes_python_and_legacy_rust_aliases() {
    let py_json = r#"{
        "id": "m1",
        "parent_id": "",
        "time": "2026-01-02 10:00:00",
        "user": "alice",
        "ip": "127.0.0.1",
        "text": "hello python",
        "edited_at": "2026-01-02 10:05:00"
    }"#;
    let m: MemoEntry = serde_json::from_str(py_json).unwrap();
    assert_eq!(m.author, "alice");
    assert_eq!(m.content, "hello python");
    assert_eq!(m.created_at, "2026-01-02 10:00:00");
    assert_eq!(m.parent_id, "");

    let out: serde_json::Value = serde_json::to_value(&m).unwrap();
    assert_eq!(out["user"], "alice");
    assert_eq!(out["text"], "hello python");
    assert_eq!(out["parent_id"], "");
    assert_eq!(out["time"], "2026-01-02 10:00:00");
}

#[test]
fn saved_remotes_catalog_roundtrips_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("remotes.json");
    let items = vec![SavedRemote {
        name: "Team Repo".to_string(),
        url: "https://example.com/team.git".to_string(),
        local_dir: "/tmp/team".to_string(),
        language: "tr".to_string(),
        last_synced_at: "2026-01-01 12:00".to_string(),
    }];
    save_saved_remotes(&p, &items).unwrap();
    let loaded = load_saved_remotes(&p);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name, "Team Repo");
    assert_eq!(loaded[0].language, "tr");
    assert_eq!(loaded[0].last_synced_at, "2026-01-01 12:00");
}

#[test]
fn system_username_and_local_ips_are_non_panicking() {
    let u = current_system_username();
    assert!(!u.trim().is_empty());
    let ips = get_local_ips();
    assert!(!ips.is_empty());
}

#[test]
fn git_exec_config_default_has_sane_timeout_and_bin() {
    let cfg = GitExecConfig::default();
    assert_eq!(cfg.git_bin, "git");
    assert!(cfg.timeout_secs >= 30);
}
