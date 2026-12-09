pub mod lan_http;
pub mod memo;
pub mod repo;

pub use lan_http::{get_local_ips, start_lan_share, LanShareConfig, LanShareHandle};
pub use memo::{
    add_memo, current_system_username, delete_memo_and_sync, delete_memo_authorized,
    edit_memo_and_sync, edit_memo_authorized, load_memos, post_memo_and_sync, save_memos,
    MemoEntry, MEMO_FILENAME,
};
pub use repo::{
    load_saved_remotes, redact_url_secrets, save_saved_remotes, CommitInfo, ConflictStrategy,
    GitError, GitRepo, SavedRemote,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn git_repo_clone_commit_branch_and_memo_permissions() {
        // Verify git binary exists before running integration test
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

        // Add memo + threaded reply and verify author permission guard
        let m1 = add_memo(&work, "alice", "第一条协作留言", None).unwrap();
        let _m2 = add_memo(&work, "bob", "收到回复", Some(m1.id.clone())).unwrap();
        assert_eq!(load_memos(&work).len(), 2);
        // Bob cannot delete Alice's memo
        assert!(!delete_memo_authorized(&work, &m1.id, "bob").unwrap());
        // Alice can delete her own memo (cascades reply)
        assert!(delete_memo_authorized(&work, &m1.id, "alice").unwrap());
        assert!(load_memos(&work).is_empty());

        // Commit & check log
        fs::write(work.join("README.md"), "hello\n").unwrap();
        repo.run(&["add", "-A"]).unwrap();
        repo.run(&["commit", "-m", "init"]).unwrap();
        let log = repo.recent_commits(5).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].subject, "init");
    }
}
