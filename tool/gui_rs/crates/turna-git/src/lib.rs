pub mod credentials;
pub mod lan_http;
pub mod memo;
pub mod repo;

pub use credentials::{
    build_http_extraheader_config, build_http_extraheader_config_with_lan, delete_https_token,
    extract_http_hostname, is_lan_http_url, is_private_lan_host, keyring_backend_status,
    keyring_lookup_candidates, load_https_token, normalize_http_origin, redact_secrets,
    resolve_token_with_reader, store_https_token, KEYRING_SERVICE, LEGACY_PYTHON_KEYRING_SERVICE,
};
pub use lan_http::{
    get_local_ips, start_lan_share, verify_lan_auth_headers, LanShareConfig, LanShareHandle,
};
pub use memo::{
    add_memo, build_memo_threads, current_system_username, delete_memo_and_sync,
    delete_memo_authorized, edit_memo_and_sync, edit_memo_authorized, load_memos,
    post_memo_and_sync, save_memos, MemoEntry, MemoThreadNode, MEMO_FILENAME,
};
pub use repo::{
    copy_to_assets_checked, load_saved_remotes, merge_resources_only_into_bundle,
    redact_url_secrets, save_saved_remotes, sync_resources_tables_only, CommitInfo,
    ConflictStrategy, GitError, GitExecConfig, GitFileStatus, GitRepo, GitStatusSummary,
    SavedRemote,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use turna_course_core::{init_new_course, NewCourseConfig};

    #[test]
    fn git_repo_clone_fallback_commit_file_only_and_python_memo_interop() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("remote.git");
        let status = Command::new("git")
            .args(["init", "--bare"])
            .arg(&bare)
            .status()
            .unwrap();
        assert!(status.success());

        let work = tmp.path().join("work");
        let repo = GitRepo::clone_from(bare.to_str().unwrap(), &work).unwrap();
        assert!(repo.is_git_repo());
        let _ = repo.run(&["config", "user.email", "test@turna.local"]);
        let _ = repo.run(&["config", "user.name", "Turna Tester"]);

        // Initial commit so HEAD exists
        fs::write(work.join("README.md"), "hello\n").unwrap();
        repo.run(&["add", "-A"]).unwrap();
        repo.run(&["commit", "-m", "init"]).unwrap();
        repo.run(&["push", "-u", "origin", "HEAD"]).unwrap();

        // Cloning into an already-cloned repo gracefully falls back to pull --ff-only
        let repo2 = GitRepo::clone_from(bare.to_str().unwrap(), &work).unwrap();
        assert!(repo2.is_git_repo());

        // Create an unrelated dirty file — post_memo_and_sync MUST NOT commit it!
        fs::write(work.join("dirty_draft.txt"), "do not commit me").unwrap();
        let m1 = post_memo_and_sync(&repo, "alice", "第一条协作留言", None).unwrap();
        assert!(work.join("dirty_draft.txt").is_file());
        let st = repo.status_short().unwrap();
        assert!(
            st.contains("dirty_draft.txt"),
            "unrelated file must remain uncommitted"
        );

        // Verify exact Python `.collaboration_memo.json` field names (`text`, `time`, `user`, `parent_id: ""`, `ip`)
        let raw_memo: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(work.join(MEMO_FILENAME)).unwrap()).unwrap();
        let msg0 = &raw_memo["messages"][0];
        assert_eq!(msg0["user"], "alice");
        assert_eq!(msg0["text"], "第一条协作留言");
        assert_eq!(msg0["parent_id"], "");
        assert!(msg0["time"].as_str().unwrap().len() >= 19);
        assert!(msg0.get("ip").is_some());

        // Reply, edit with edited_at, and verify author permission guard + cascade delete
        let _m2 = add_memo(&work, "bob", "收到回复", Some(m1.id.clone())).unwrap();
        assert_eq!(load_memos(&work).len(), 2);
        assert!(edit_memo_authorized(&work, &m1.id, "alice", "修改后的留言").unwrap());
        let loaded = load_memos(&work);
        assert_eq!(loaded[0].content, "修改后的留言");
        assert!(loaded[0].edited_at.is_some());
        assert!(!delete_memo_authorized(&work, &m1.id, "bob").unwrap());
        assert!(delete_memo_authorized(&work, &m1.id, "alice").unwrap());
        assert!(load_memos(&work).is_empty());
    }

    #[test]
    fn copy_to_assets_preserves_media_and_sync_resources_fails_on_corrupt_json() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_dir = tmp.path().join("repo");
        let mut bundle = init_new_course(&repo_dir, &NewCourseConfig::default()).unwrap();
        let img = repo_dir.join("media/images/tea.png");
        fs::create_dir_all(img.parent().unwrap()).unwrap();
        fs::write(&img, b"\x89PNG").unwrap();
        fs::write(repo_dir.join(MEMO_FILENAME), r#"{"messages":[]}"#).unwrap();

        let repo = GitRepo::new(&repo_dir);
        let assets_dir = tmp.path().join("assets/courses");
        let n = repo.copy_to_assets(&assets_dir, "tr").unwrap();
        assert!(n >= 5);
        assert!(assets_dir.join("tr/media/images/tea.png").is_file());
        assert!(!assets_dir.join("tr").join(MEMO_FILENAME).exists());

        // Corrupt vocab.json must fail cleanly instead of silently wiping
        fs::write(repo_dir.join("vocab.json"), "{ invalid json").unwrap();
        assert!(repo.sync_resources_with_course(&mut bundle, "tr").is_err());
    }

    #[test]
    fn lan_http_auth_verification_and_end_to_end_clone_and_push() {
        // 1. Strict auth tests (no substring bypass!)
        assert!(verify_lan_auth_headers(
            "GET / HTTP/1.1\r\nAuthorization: Bearer secret123\r\n",
            "secret123"
        ));
        assert!(!verify_lan_auth_headers(
            "GET / HTTP/1.1\r\nAuthorization: Bearer xsecret123y\r\n",
            "secret123"
        ));
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode("turna:secret123");
        assert!(verify_lan_auth_headers(
            &format!("GET / HTTP/1.1\r\nAuthorization: Basic {b64}\r\n"),
            "secret123"
        ));
        assert!(verify_lan_auth_headers(
            "GET / HTTP/1.1\r\nX-Turna-Token: secret123\r\n",
            "secret123"
        ));

        // 2. Secret redaction
        let redacted = redact_secrets(
            "git -c http.https://example.com.extraheader=Authorization: Bearer tok9999 clone https://u:pass@example.com/r.git",
            &["tok9999"],
        );
        assert!(!redacted.contains("tok9999"));
        assert!(!redacted.contains("u:pass"));

        // 3. Real end-to-end LAN Smart HTTP clone + authenticated push!
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let host_root = tmp.path().join("host");
            let server_repo = host_root.join("course.git");
            fs::create_dir_all(&server_repo).unwrap();
            assert!(Command::new("git")
                .args(["init", "--bare"])
                .arg(&server_repo)
                .status()
                .unwrap()
                .success());

            let cfg = LanShareConfig {
                repo_dir: host_root.clone(),
                bind_addr: "127.0.0.1".to_string(),
                port: 29765,
                access_token: "lan-secret-42".to_string(),
                read_only: false,
                allowed_ips: vec!["127.0.0.1".to_string()],
                git_bin: "git".to_string(),
            };
            let mut handle = start_lan_share(cfg).await.unwrap();
            let port = handle.bound_addr.port();
            let url = format!("http://127.0.0.1:{port}/course.git");

            // Unauthenticated clone must fail
            let unauth_dir = tmp.path().join("unauth");
            assert!(GitRepo::clone_from(&url, &unauth_dir).is_err());

            // Authenticated clone via GitExecConfig.https_token must succeed!
            let client_dir = tmp.path().join("client");
            let exec_cfg = GitExecConfig {
                https_token: Some("lan-secret-42".to_string()),
                ..Default::default()
            };
            let client = GitRepo::clone_from_with_config(&url, &client_dir, exec_cfg).unwrap();
            let _ = client.run(&["config", "user.email", "lan@turna.local"]);
            let _ = client.run(&["config", "user.name", "LanTester"]);

            // Authenticated push over LAN Smart HTTP must succeed!
            fs::write(client_dir.join("hello.txt"), "pushed over LAN!\n").unwrap();
            client.run(&["add", "hello.txt"]).unwrap();
            client.run(&["commit", "-m", "lan push test"]).unwrap();
            let push_out = client.run_network(&["push", "-u", "origin", "HEAD"]);
            assert!(push_out.is_ok(), "LAN push failed: {:?}", push_out);

            // Verify server bare repo received the commit
            let srv = GitRepo::new(&server_repo);
            let commits = srv.recent_commits(5).unwrap();
            assert_eq!(commits.len(), 1);
            assert_eq!(commits[0].subject, "lan push test");

            handle.stop();
        });
    }
}
