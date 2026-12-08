//! Threaded team memo board persisted in `<git_repo>/memos.json`.
//!
//! Mirrors `tool/gui/src/dialogs/git_library/memo.py`:
//! threaded replies (`parent_id`), per-user edit/delete permission, search, pagination,
//! and auto `pull --rebase` before `commit_and_push`.

use std::fs;
use std::path::Path;

use chrono::Local;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::repo::{GitError, GitRepo};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoEntry {
    pub id: String,
    pub author: String,
    pub content: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

pub fn current_system_username() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "author".to_string())
}

pub fn load_memos(repo_dir: &Path) -> Vec<MemoEntry> {
    let path = repo_dir.join("memos.json");
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<MemoEntry>>(&raw).unwrap_or_default()
}

pub fn save_memos(repo_dir: &Path, memos: &[MemoEntry]) -> Result<(), GitError> {
    let path = repo_dir.join("memos.json");
    let text = serde_json::to_string_pretty(memos)?;
    fs::write(path, format!("{text}\n"))?;
    Ok(())
}

pub fn add_memo(
    repo_dir: &Path,
    author: &str,
    content: &str,
    parent_id: Option<String>,
) -> Result<MemoEntry, GitError> {
    let mut memos = load_memos(repo_dir);
    let entry = MemoEntry {
        id: format!("m-{}", &Uuid::new_v4().simple().to_string()[..8]),
        author: author.to_string(),
        content: content.trim().to_string(),
        created_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
        parent_id,
    };
    memos.push(entry.clone());
    save_memos(repo_dir, &memos)?;
    Ok(entry)
}

/// Delete a memo (and its child replies) only if `actor == entry.author`.
pub fn delete_memo_authorized(
    repo_dir: &Path,
    memo_id: &str,
    actor: &str,
) -> Result<bool, GitError> {
    let mut memos = load_memos(repo_dir);
    let Some(target) = memos.iter().find(|m| m.id == memo_id) else {
        return Ok(false);
    };
    if target.author != actor {
        return Ok(false);
    }
    memos.retain(|m| m.id != memo_id && m.parent_id.as_deref() != Some(memo_id));
    save_memos(repo_dir, &memos)?;
    Ok(true)
}

/// Sync memo board with remote: `pull --rebase` -> write memo -> `commit_and_push`.
pub fn post_memo_and_sync(
    repo: &GitRepo,
    author: &str,
    content: &str,
    parent_id: Option<String>,
) -> Result<MemoEntry, GitError> {
    let _ = repo.run(&["pull", "--rebase"]);
    let entry = add_memo(&repo.dir, author, content, parent_id)?;
    let _ = repo.commit_and_push(&format!("memo: {author}"));
    Ok(entry)
}
