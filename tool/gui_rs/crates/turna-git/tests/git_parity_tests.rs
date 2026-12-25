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
    let s = redact_secrets(
        "fatal: Authorization: Bearer super_secret_999 failed",
        &["super_secret_999"],
    );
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

#[test]
fn keyring_fallback_to_legacy_python_service_and_backend_status() {
    assert_eq!(
        extract_http_hostname("https://alice:pw@GitHub.com/org/repo.git").as_deref(),
        Some("github.com")
    );
    assert_eq!(
        extract_http_hostname("http://192.168.1.5:8765/course.git").as_deref(),
        Some("192.168.1.5")
    );
    assert_eq!(
        extract_http_hostname("https://[::1]:8443/repo.git").as_deref(),
        Some("::1")
    );
    assert_eq!(extract_http_hostname("git@github.com:org/repo.git"), None);

    let candidates = keyring_lookup_candidates("https://alice:pw@GitHub.com/org/repo.git");
    assert_eq!(
        candidates[0],
        (KEYRING_SERVICE, "https://GitHub.com".to_string())
    );
    assert_eq!(
        candidates[1],
        (LEGACY_PYTHON_KEYRING_SERVICE, "github.com".to_string())
    );

    // Fallback hits legacy Python "turna.git" (account = hostname) when primary misses
    let fallback_tok =
        resolve_token_with_reader("https://github.com/org/repo.git", |service, account| {
            if service == LEGACY_PYTHON_KEYRING_SERVICE && account == "github.com" {
                Ok(Some("legacy_py_token_789".to_string()))
            } else {
                Ok(None)
            }
        })
        .unwrap();
    assert_eq!(fallback_tok.as_deref(), Some("legacy_py_token_789"));

    // Primary service takes precedence over legacy Python service
    let primary_tok =
        resolve_token_with_reader("https://github.com/org/repo.git", |service, _account| {
            if service == KEYRING_SERVICE {
                Ok(Some("primary_rs_token".to_string()))
            } else {
                Ok(Some("legacy_py_token_789".to_string()))
            }
        })
        .unwrap();
    assert_eq!(primary_tok.as_deref(), Some("primary_rs_token"));

    // Keyring backend diagnostic status helper does not panic and returns non-empty diagnostic
    let (_avail, diag) = keyring_backend_status();
    assert!(!diag.trim().is_empty());
}

#[test]
fn build_http_extraheader_restricts_http_by_default_and_allows_lan_opt_in() {
    assert_eq!(
        build_http_extraheader_config("https://github.com/org/repo.git", "tok_1").as_deref(),
        Some("http.https://github.com.extraheader=Authorization: Bearer tok_1")
    );
    // Default helper must NOT inject Authorization header on cleartext http://
    assert_eq!(
        build_http_extraheader_config("http://github.com/org/repo.git", "tok_1"),
        None
    );
    assert_eq!(
        build_http_extraheader_config("http://192.168.1.5:8765/course.git", "tok_1"),
        None
    );
    // Explicit LAN opt-in allows http://
    assert_eq!(
        build_http_extraheader_config_with_lan(
            "http://192.168.1.5:8765/course.git",
            "tok_lan",
            true
        )
        .as_deref(),
        Some("http.http://192.168.1.5:8765.extraheader=Authorization: Bearer tok_lan")
    );
    assert_eq!(
        build_http_extraheader_config_with_lan(
            "http://192.168.1.5:8765/course.git",
            "tok_lan",
            false
        ),
        None
    );

    assert!(is_lan_http_url("http://127.0.0.1:8765/course.git"));
    assert!(is_lan_http_url("http://192.168.1.10:8765/course.git"));
    assert!(is_lan_http_url("http://10.0.0.5/course.git"));
    assert!(is_lan_http_url("http://localhost:8765/course.git"));
    assert!(!is_lan_http_url("http://example.com/course.git"));
    assert!(!is_lan_http_url("https://127.0.0.1:8765/course.git"));
}

#[test]
fn lan_http_records_peers_only_after_auth_and_logs_error_diagnostics() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = LanShareConfig {
            repo_dir: tmp.path().to_path_buf(),
            bind_addr: "127.0.0.1".to_string(),
            port: 0,
            access_token: "sec-42".to_string(),
            read_only: true,
            allowed_ips: vec!["127.0.0.1".to_string()],
            git_bin: "nonexistent_git_bin_turna_test_xyz".to_string(),
        };
        let mut handle = start_lan_share(cfg).await.unwrap();
        let addr = handle.bound_addr;

        async fn send_raw(addr: std::net::SocketAddr, req: &[u8]) -> String {
            let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
            let _ = s.write_all(req).await;
            let mut out = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                match s.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => out.extend_from_slice(&buf[..n]),
                    Err(_) if !out.is_empty() => break,
                    Err(e) => panic!("unexpected TCP read error: {e}"),
                }
            }
            String::from_utf8_lossy(&out).into_owned()
        }

        // 1. Unauthenticated request -> 401, peer NOT recorded, 401 logged
        let resp1 = send_raw(
            addr,
            b"GET /course.git/info/refs HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert!(resp1.contains("401 Unauthorized"), "got: {resp1}");
        assert!(
            handle.active_peers().is_empty(),
            "unauthorized peer must NOT be recorded in peers"
        );
        assert!(
            handle
                .recent_logs()
                .iter()
                .any(|l| l.contains("401 Unauthorized")),
            "401 diagnostic must be logged: {:?}",
            handle.recent_logs()
        );

        // 2. Authenticated push on read-only server -> 403, peer IS recorded, 403 logged
        let resp2 = send_raw(
            addr,
            b"POST /course.git/git-receive-pack HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer sec-42\r\nContent-Length: 0\r\n\r\n",
        )
        .await;
        assert!(resp2.contains("403 Forbidden"), "got: {resp2}");
        assert_eq!(handle.active_peers(), vec!["127.0.0.1".to_string()]);
        assert!(
            handle
                .recent_logs()
                .iter()
                .any(|l| l.contains("403 Forbidden") && l.contains("read-only")),
            "403 read-only diagnostic must be logged: {:?}",
            handle.recent_logs()
        );

        // 3. Authenticated GET with invalid git_bin -> 500 logged
        let resp3 = send_raw(
            addr,
            b"GET /course.git/info/refs?service=git-upload-pack HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer sec-42\r\n\r\n",
        )
        .await;
        assert!(resp3.contains("500 Internal Server Error"), "got: {resp3}");
        assert!(
            handle
                .recent_logs()
                .iter()
                .any(|l| l.contains("500 Internal Server Error")),
            "500 diagnostic must be logged: {:?}",
            handle.recent_logs()
        );
        handle.stop();

        // 4. IP allowlist rejection -> 403, peer NOT recorded, 403 logged
        let cfg_ip = LanShareConfig {
            repo_dir: tmp.path().to_path_buf(),
            bind_addr: "127.0.0.1".to_string(),
            port: 0,
            access_token: String::new(),
            read_only: false,
            allowed_ips: vec!["10.255.255.254".to_string()],
            git_bin: "git".to_string(),
        };
        let mut handle_ip = start_lan_share(cfg_ip).await.unwrap();
        let resp4 = send_raw(
            handle_ip.bound_addr,
            b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert!(resp4.contains("403 Forbidden"), "got: {resp4}");
        assert!(handle_ip.active_peers().is_empty());
        assert!(handle_ip
            .recent_logs()
            .iter()
            .any(|l| l.contains("403 Forbidden") && l.contains("IP")));
        handle_ip.stop();
    });
}

#[test]
fn copy_to_assets_checked_enforces_overwrite_flag_and_custom_root() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_dir = tmp.path().join("cloned_es");
    let custom_root = tmp.path().join("custom_flutter_root");
    let cfg = turna_course_core::NewCourseConfig {
        language: "es".to_string(),
        ..Default::default()
    };
    let _ = turna_course_core::init_new_course(&repo_dir, &cfg).unwrap();

    // Invalid lang_code rejected
    assert!(matches!(
        copy_to_assets_checked(&repo_dir, Some(&custom_root), "../evil", false),
        Err(GitError::InvalidInput(_))
    ));

    // First copy succeeds
    let target = copy_to_assets_checked(&repo_dir, Some(&custom_root), "es", false).unwrap();
    assert_eq!(target, custom_root.join("assets/courses/es"));
    assert!(target.join("index.json").is_file());

    // Second copy with overwrite == false returns TargetExists with file count
    let err = copy_to_assets_checked(&repo_dir, Some(&custom_root), "es", false).unwrap_err();
    match err {
        GitError::TargetExists {
            target: err_target,
            file_count,
        } => {
            assert_eq!(err_target, target);
            assert!(file_count >= 2);
        }
        other => panic!("expected GitError::TargetExists, got {other:?}"),
    }

    // Overwrite == true succeeds
    let target2 = copy_to_assets_checked(&repo_dir, Some(&custom_root), "es", true).unwrap();
    assert_eq!(target2, target);
}

#[test]
fn sync_resources_tables_only_merges_without_clobbering_concurrent_section_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let local_dir = tmp.path().join("local_course");
    let repo_dir = tmp.path().join("git_repo");

    let mut local_bundle = turna_course_core::init_new_course(
        &local_dir,
        &turna_course_core::NewCourseConfig::default(),
    )
    .unwrap();
    local_bundle.vocab.push(turna_course_core::VocabEntry {
        id: "w-local-only".to_string(),
        term: "kalem".to_string(),
        translation: "笔".to_string(),
        ..Default::default()
    });
    turna_course_core::write_files_to_dir(&local_bundle, &local_dir).unwrap();

    let mut repo_bundle = turna_course_core::init_new_course(
        &repo_dir,
        &turna_course_core::NewCourseConfig::default(),
    )
    .unwrap();
    repo_bundle.vocab.push(turna_course_core::VocabEntry {
        id: "w-repo-only".to_string(),
        term: "defter".to_string(),
        translation: "笔记本".to_string(),
        ..Default::default()
    });
    repo_bundle
        .expressions
        .push(turna_course_core::ExpressionEntry {
            id: "e-repo-only".to_string(),
            term: "Günaydın".to_string(),
            translation: "早上好".to_string(),
            ..Default::default()
        });
    repo_bundle
        .grammar_points
        .push(turna_course_core::GrammarPoint {
            id: "g-repo-only".to_string(),
            title: "后缀和谐".to_string(),
            explanation: "元音和谐规则".to_string(),
            ..Default::default()
        });
    turna_course_core::write_files_to_dir(&repo_bundle, &repo_dir).unwrap();

    // Simulate concurrent edits in the live UI bundle BEFORE async sync completes
    let mut live_bundle = local_bundle.clone();
    live_bundle.sections[0].name = "Concurrent Live Section Edit".to_string();
    live_bundle.vocab.push(turna_course_core::VocabEntry {
        id: "w-concurrent-ui".to_string(),
        term: "masa".to_string(),
        translation: "桌子".to_string(),
        ..Default::default()
    });

    let (synced_v, synced_e, synced_g, summary) =
        sync_resources_tables_only(&local_dir, &repo_dir).unwrap();
    assert!(summary.contains("三表双向同步完成"));

    let (av, ae, ag) =
        merge_resources_only_into_bundle(&mut live_bundle, synced_v, synced_e, synced_g);
    assert_eq!((av, ae, ag), (1, 1, 1));

    // Concurrent section edit & concurrent local vocab addition MUST be preserved!
    assert_eq!(live_bundle.sections[0].name, "Concurrent Live Section Edit");
    assert!(live_bundle.vocab.iter().any(|w| w.id == "w-concurrent-ui"));
    assert!(live_bundle.vocab.iter().any(|w| w.id == "w-local-only"));
    assert!(live_bundle.vocab.iter().any(|w| w.id == "w-repo-only"));
    assert!(live_bundle
        .expressions
        .iter()
        .any(|e| e.id == "e-repo-only"));
    assert!(live_bundle
        .grammar_points
        .iter()
        .any(|g| g.id == "g-repo-only"));

    // Repo disk vocab.json must now also contain w-local-only
    let repo_reloaded = turna_course_core::load_course(&repo_dir).unwrap();
    assert!(repo_reloaded.vocab.iter().any(|w| w.id == "w-local-only"));
}

#[test]
fn one_shot_override_token_works_without_saving_to_keyring() {
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let tmp = tempfile::tempdir().unwrap();
        let host_root = tmp.path().join("host");
        let server_repo = host_root.join("course.git");
        std::fs::create_dir_all(&server_repo).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "--bare"])
            .arg(&server_repo)
            .status()
            .unwrap()
            .success());

        let cfg = LanShareConfig {
            repo_dir: host_root.clone(),
            bind_addr: "127.0.0.1".to_string(),
            port: 0,
            access_token: "oneshot-secret-99".to_string(),
            read_only: false,
            allowed_ips: vec!["127.0.0.1".to_string()],
            git_bin: "git".to_string(),
        };
        let mut handle = start_lan_share(cfg).await.unwrap();
        let url = format!("http://127.0.0.1:{}/course.git", handle.bound_addr.port());

        let client_dir = tmp.path().join("client");
        let repo = GitRepo::clone_from_with_token(
            &url,
            &client_dir,
            GitExecConfig::default(),
            Some("oneshot-secret-99"),
        )
        .expect("clone with one-shot override token should succeed");
        assert!(repo.is_git_repo());

        // A fresh GitRepo handle with NO stored token succeeds when given a one-shot override
        let clean_repo = GitRepo::new(&client_dir);
        assert!(clean_repo.fetch().is_err());
        assert!(clean_repo
            .fetch_with_token(Some("oneshot-secret-99"))
            .is_ok());
        assert!(clean_repo
            .with_override_token(Some("oneshot-secret-99"))
            .fetch()
            .is_ok());

        handle.stop();
    });
}

#[test]
fn memos_sorted_chronologically_and_build_memo_threads_supports_arbitrary_depth() {
    let tmp = tempfile::tempdir().unwrap();
    let entries = vec![
        // Out of chronological order + 5 levels deep (depths 0..=5) + orphan + cycle
        MemoEntry {
            id: "d5".to_string(),
            parent_id: "d4".to_string(),
            created_at: "2026-01-01 10:05:00".to_string(),
            author: "f".to_string(),
            ip: String::new(),
            content: "depth 5".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "d2".to_string(),
            parent_id: "d1".to_string(),
            created_at: "2026-01-01 10:02:00".to_string(),
            author: "c".to_string(),
            ip: String::new(),
            content: "depth 2".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "d0".to_string(),
            parent_id: String::new(),
            created_at: "2026-01-01 10:00:00".to_string(),
            author: "a".to_string(),
            ip: String::new(),
            content: "depth 0".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "d4".to_string(),
            parent_id: "d3".to_string(),
            created_at: "2026-01-01 10:04:00".to_string(),
            author: "e".to_string(),
            ip: String::new(),
            content: "depth 4".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "d1".to_string(),
            parent_id: "d0".to_string(),
            created_at: "2026-01-01 10:01:00".to_string(),
            author: "b".to_string(),
            ip: String::new(),
            content: "depth 1".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "d3".to_string(),
            parent_id: "d2".to_string(),
            created_at: "2026-01-01 10:03:00".to_string(),
            author: "d".to_string(),
            ip: String::new(),
            content: "depth 3".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "orphan".to_string(),
            parent_id: "missing-parent".to_string(),
            created_at: "2026-01-01 09:30:00".to_string(),
            author: "g".to_string(),
            ip: String::new(),
            content: "orphan root".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "cyc-a".to_string(),
            parent_id: "cyc-b".to_string(),
            created_at: "2026-01-01 11:00:00".to_string(),
            author: "h".to_string(),
            ip: String::new(),
            content: "cycle a".to_string(),
            edited_at: None,
        },
        MemoEntry {
            id: "cyc-b".to_string(),
            parent_id: "cyc-a".to_string(),
            created_at: "2026-01-01 11:01:00".to_string(),
            author: "i".to_string(),
            ip: String::new(),
            content: "cycle b".to_string(),
            edited_at: None,
        },
    ];
    save_memos(tmp.path(), &entries).unwrap();

    // 1. load_memos returns strictly chronological order by time
    let loaded = load_memos(tmp.path());
    let times: Vec<&str> = loaded.iter().map(|m| m.created_at.as_str()).collect();
    let mut sorted_times = times.clone();
    sorted_times.sort();
    assert_eq!(times, sorted_times);
    assert_eq!(loaded[0].id, "orphan");
    assert_eq!(loaded[1].id, "d0");

    // 2. build_memo_threads supports arbitrary depth (depth 5!) and handles orphans & cycles safely
    let forest = build_memo_threads(&loaded);
    assert_eq!(forest[0].entry.id, "orphan");
    assert_eq!(forest[0].depth, 0);

    let chain_root = forest.iter().find(|n| n.entry.id == "d0").unwrap();
    let flat = chain_root.flatten();
    let pairs: Vec<(usize, &str)> = flat.iter().map(|(d, e)| (*d, e.id.as_str())).collect();
    assert_eq!(
        pairs,
        vec![
            (0, "d0"),
            (1, "d1"),
            (2, "d2"),
            (3, "d3"),
            (4, "d4"),
            (5, "d5"),
        ]
    );

    // Every entry (including detached cycles) emitted exactly once without infinite recursion
    let total_nodes: usize = forest.iter().map(|n| n.flatten().len()).sum();
    assert_eq!(total_nodes, entries.len());
}

#[test]
fn lan_http_returns_400_on_truncated_chunked_stream() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = tempfile::tempdir().unwrap();
        let cfg = LanShareConfig {
            repo_dir: tmp.path().to_path_buf(),
            bind_addr: "127.0.0.1".to_string(),
            port: 0,
            access_token: String::new(),
            read_only: true,
            allowed_ips: vec!["127.0.0.1".to_string()],
            git_bin: "git".to_string(),
        };
        let mut handle = start_lan_share(cfg).await.unwrap();
        let mut stream = tokio::net::TcpStream::connect(handle.bound_addr)
            .await
            .unwrap();
        stream
            .write_all(
                b"POST /course.git/git-upload-pack HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello",
            )
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 400 Bad Request"), "resp={resp}");
        handle.stop();
    });
}
