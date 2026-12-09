//! Threaded team memo board 100% interoperable with Python GUI's `.collaboration_memo.json`:
//! `{"messages": [{"id", "parent_id": "", "time": "YYYY-MM-DD HH:MM:SS", "user", "ip", "text", "edited_at"}]}`.
//!
//! Also accepts legacy read aliases (`content`, `created_at`, `author`, `null` `parent_id`)
//! and fallback migration from `memos.json`.
//!
//! Mirrors `tool/gui/src/dialogs/git_library/memo.py`.

use std::fs;
use std::path::Path;

use chrono::Local;
use serde::{Deserialize, Deserializer, Serialize};
use turna_course_core::write_json_atomic;
use uuid::Uuid;

use crate::lan_http::get_local_ips;
use crate::repo::{GitError, GitRepo};

pub const MEMO_FILENAME: &str = ".collaboration_memo.json";
const LEGACY_MEMO_FILENAME: &str = "memos.json";

fn deserialize_nullable_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoEntry {
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    pub parent_id: String,
    #[serde(rename = "time", alias = "created_at", default)]
    pub created_at: String,
    #[serde(rename = "user", alias = "author", default)]
    pub author: String,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    pub ip: String,
    #[serde(rename = "text", alias = "content", default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<String>,
}

impl MemoEntry {
    pub fn parent_id_opt(&self) -> Option<&str> {
        let p = self.parent_id.trim();
        (!p.is_empty()).then_some(p)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct MemoFileEnvelope {
    #[serde(default)]
    messages: Vec<MemoEntry>,
}

pub fn current_system_username() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "author".to_string())
}

pub fn load_memos(repo_dir: &Path) -> Vec<MemoEntry> {
    let primary = repo_dir.join(MEMO_FILENAME);
    if let Ok(raw) = fs::read_to_string(&primary) {
        if let Ok(env) = serde_json::from_str::<MemoFileEnvelope>(&raw) {
            return env.messages;
        }
        if let Ok(list) = serde_json::from_str::<Vec<MemoEntry>>(&raw) {
            return list;
        }
    }
    let legacy = repo_dir.join(LEGACY_MEMO_FILENAME);
    if let Ok(raw) = fs::read_to_string(&legacy) {
        if let Ok(list) = serde_json::from_str::<Vec<MemoEntry>>(&raw) {
            return list;
        }
    }
    Vec::new()
}

pub fn save_memos(repo_dir: &Path, memos: &[MemoEntry]) -> Result<(), GitError> {
    let path = repo_dir.join(MEMO_FILENAME);
    let env = MemoFileEnvelope {
        messages: memos.to_vec(),
    };
    write_json_atomic(&path, &env)
        .map_err(|e| GitError::InvalidInput(format!("写入 {MEMO_FILENAME} 失败: {e}")))
}

pub fn add_memo(
    repo_dir: &Path,
    author: &str,
    content: &str,
    parent_id: Option<String>,
) -> Result<MemoEntry, GitError> {
    let mut memos = load_memos(repo_dir);
    let ip = get_local_ips()
        .into_iter()
        .next()
        .unwrap_or_else(|| "未知".to_string());
    let entry = MemoEntry {
        id: Uuid::new_v4().simple().to_string()[..12].to_string(),
        parent_id: parent_id.unwrap_or_default().trim().to_string(),
        created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        author: author.trim().to_string(),
        ip,
        content: content.trim().to_string(),
        edited_at: None,
    };
    memos.push(entry.clone());
    save_memos(repo_dir, &memos)?;
    Ok(entry)
}

/// Edit a memo's content only if `actor == entry.author`, recording `edited_at`.
pub fn edit_memo_authorized(
    repo_dir: &Path,
    memo_id: &str,
    actor: &str,
    new_content: &str,
) -> Result<bool, GitError> {
    let mut memos = load_memos(repo_dir);
    let Some(target) = memos.iter_mut().find(|m| m.id == memo_id) else {
        return Ok(false);
    };
    if target.author != actor {
        return Ok(false);
    }
    target.content = new_content.trim().to_string();
    target.edited_at = Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
    save_memos(repo_dir, &memos)?;
    Ok(true)
}

/// Delete a memo (and all descendant replies) only if `actor == entry.author`.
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
    let mut to_remove = std::collections::HashSet::new();
    to_remove.insert(memo_id.to_string());
    loop {
        let mut added = false;
        for m in &memos {
            if !m.parent_id.is_empty()
                && to_remove.contains(&m.parent_id)
                && to_remove.insert(m.id.clone())
            {
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    memos.retain(|m| !to_remove.contains(&m.id));
    save_memos(repo_dir, &memos)?;
    Ok(true)
}

/// Sync memo board with remote: `pull --rebase` (if origin configured) -> write memo ->
/// stage/commit/push ONLY `.collaboration_memo.json`, propagating remote sync errors.
pub fn post_memo_and_sync(
    repo: &GitRepo,
    author: &str,
    content: &str,
    parent_id: Option<String>,
) -> Result<MemoEntry, GitError> {
    if repo.remote_origin_url().is_some() {
        repo.pull_rebase()?;
    }
    let entry = add_memo(&repo.dir, author, content, parent_id)?;
    let snippet: String = entry.content.chars().take(20).collect();
    repo.commit_and_push_file(MEMO_FILENAME, &format!("留言: {snippet}"))?;
    Ok(entry)
}

/// Edit memo & sync ONLY `.collaboration_memo.json` to remote.
pub fn edit_memo_and_sync(
    repo: &GitRepo,
    memo_id: &str,
    actor: &str,
    new_content: &str,
) -> Result<bool, GitError> {
    if repo.remote_origin_url().is_some() {
        repo.pull_rebase()?;
    }
    let ok = edit_memo_authorized(&repo.dir, memo_id, actor, new_content)?;
    if ok {
        repo.commit_and_push_file(MEMO_FILENAME, &format!("编辑留言: {actor}"))?;
    }
    Ok(ok)
}

/// Delete memo & sync ONLY `.collaboration_memo.json` to remote.
pub fn delete_memo_and_sync(
    repo: &GitRepo,
    memo_id: &str,
    actor: &str,
) -> Result<bool, GitError> {
    if repo.remote_origin_url().is_some() {
        repo.pull_rebase()?;
    }
    let ok = delete_memo_authorized(&repo.dir, memo_id, actor)?;
    if ok {
        repo.commit_and_push_file(MEMO_FILENAME, &format!("删除留言: {actor}"))?;
    }
    Ok(ok)
}
