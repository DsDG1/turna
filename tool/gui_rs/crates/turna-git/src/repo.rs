//! Git library repository operations via system `git` CLI.
//!
//! Mirrors `tool/gui/src/backend/git_library.py`:
//! clone, status, branch CRUD, pull --ff-only with 3-way conflict strategies
//! (Rebase / Stash+Pull+Pop / Abort), push diff-stat preview, commit log,
//! reset/revert, and bidirectional resource pool sync.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use turna_course_core::CourseBundle;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("Git 命令执行失败 ({cmd}): {stderr}")]
    CommandFailed { cmd: String, stderr: String },
    #[error("无法启动 git 可执行文件: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("JSON 解析错误: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedRemote {
    pub name: String,
    pub url: String,
    pub local_dir: String,
    pub language: String,
    #[serde(default)]
    pub last_synced_at: String,
}

/// Redact inline credentials in HTTPS URLs (`https://user:token@host` -> `https://***@host`).
pub fn redact_url_secrets(url: &str) -> String {
    if let Some(scheme_end) = url.find("://") {
        let rest = &url[scheme_end + 3..];
        if let Some(at_pos) = rest.find('@') {
            return format!("{}://***@{}", &url[..scheme_end], &rest[at_pos + 1..]);
        }
    }
    url.to_string()
}

/// Persistent catalog of saved Git remotes (mirrors `git_remote_catalog.py`).
pub fn load_saved_remotes(catalog_path: &Path) -> Vec<SavedRemote> {
    let Ok(raw) = fs::read_to_string(catalog_path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_saved_remotes(catalog_path: &Path, remotes: &[SavedRemote]) -> Result<(), GitError> {
    if let Some(p) = catalog_path.parent() {
        fs::create_dir_all(p)?;
    }
    let text = serde_json::to_string_pretty(remotes)?;
    fs::write(catalog_path, format!("{text}\n"))?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictStrategy {
    Rebase,
    StashPullPop,
    Abort,
}

#[derive(Debug, Clone)]
pub struct GitRepo {
    pub dir: PathBuf,
    pub git_bin: String,
}

impl GitRepo {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            dir: dir.as_ref().to_path_buf(),
            git_bin: "git".to_string(),
        }
    }

    pub fn is_git_repo(&self) -> bool {
        self.dir.join(".git").exists()
    }

    pub fn run(&self, args: &[&str]) -> Result<String, GitError> {
        let out = Command::new(&self.git_bin)
            .current_dir(&self.dir)
            .args(args)
            .output()?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(GitError::CommandFailed {
                cmd: format!("git {}", args.join(" ")),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    }

    pub fn clone_from(url: &str, target_dir: impl AsRef<Path>) -> Result<Self, GitError> {
        let target = target_dir.as_ref();
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        let out = Command::new("git")
            .args(["clone", url])
            .arg(target)
            .output()?;
        if out.status.success() {
            Ok(Self::new(target))
        } else {
            Err(GitError::CommandFailed {
                cmd: format!("git clone {url}"),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    }

    pub fn current_branch(&self) -> Result<String, GitError> {
        self.run(&["rev-parse", "--abbrev-ref", "HEAD"])
    }

    pub fn list_branches(&self) -> Result<Vec<String>, GitError> {
        let out = self.run(&["branch", "--format=%(refname:short)"])?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    pub fn create_branch(&self, name: &str) -> Result<String, GitError> {
        self.run(&["checkout", "-b", name])
    }

    pub fn checkout_branch(&self, name: &str) -> Result<String, GitError> {
        self.run(&["checkout", name])
    }

    pub fn delete_branch(&self, name: &str) -> Result<String, GitError> {
        self.run(&["branch", "-d", name])
    }

    pub fn status_short(&self) -> Result<String, GitError> {
        self.run(&["status", "-s"])
    }

    pub fn diff_stat_head(&self) -> Result<String, GitError> {
        self.run(&["diff", "--stat", "HEAD"])
    }

    pub fn pull_ff_only(&self) -> Result<String, GitError> {
        self.run(&["pull", "--ff-only"])
    }

    pub fn resolve_pull_conflict(&self, strategy: ConflictStrategy) -> Result<String, GitError> {
        match strategy {
            ConflictStrategy::Rebase => self.run(&["pull", "--rebase"]),
            ConflictStrategy::StashPullPop => {
                let _ = self.run(&["stash", "push", "-u", "-m", "turna-gui-auto-stash"])?;
                let pull_out = self.run(&["pull", "--rebase"])?;
                let pop_out = self.run(&["stash", "pop"])?;
                Ok(format!("{pull_out}\n{pop_out}"))
            }
            ConflictStrategy::Abort => {
                let _ = self.run(&["rebase", "--abort"]);
                let _ = self.run(&["merge", "--abort"]);
                Ok("已放弃本次拉取/合并".to_string())
            }
        }
    }

    pub fn commit_and_push(&self, message: &str) -> Result<String, GitError> {
        let _ = self.run(&["add", "-A"])?;
        let status = self.status_short()?;
        if !status.is_empty() {
            let _ = self.run(&["commit", "-m", message])?;
        }
        self.run(&["push"])
    }

    pub fn recent_commits(&self, limit: usize) -> Result<Vec<CommitInfo>, GitError> {
        let fmt = "--pretty=format:%h\t%an\t%ad\t%s";
        let lim = format!("-n{}", limit.max(1));
        let out = self.run(&["log", &lim, "--date=short", fmt])?;
        let mut commits = Vec::new();
        for line in out.lines() {
            let parts: Vec<&str> = line.splitn(4, '\t').collect();
            if parts.len() == 4 {
                commits.push(CommitInfo {
                    hash: parts[0].to_string(),
                    author: parts[1].to_string(),
                    date: parts[2].to_string(),
                    subject: parts[3].to_string(),
                });
            }
        }
        Ok(commits)
    }

    pub fn reset_to(&self, hash: &str, hard: bool) -> Result<String, GitError> {
        self.run(&["reset", if hard { "--hard" } else { "--soft" }, hash])
    }

    pub fn revert_commit(&self, hash: &str) -> Result<String, GitError> {
        self.run(&["revert", "--no-edit", hash])
    }

    pub fn fetch(&self) -> Result<String, GitError> {
        self.run(&["fetch", "--all", "--prune"])
    }

    /// List relative file paths inside the cloned repository (excluding `.git/`).
    pub fn list_files(&self) -> Vec<String> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                if name == ".git" || name == ".backups" {
                    continue;
                }
                if path.is_dir() {
                    walk(base, &path, out);
                } else if let Ok(rel) = path.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir, &self.dir, &mut out);
        out.sort();
        out
    }

    /// Copy course JSON files from this cloned repo into `assets_courses_dir/<lang_code>/`.
    pub fn copy_to_assets(&self, assets_courses_dir: &Path, lang_code: &str) -> Result<usize, GitError> {
        let target = assets_courses_dir.join(lang_code.trim());
        fs::create_dir_all(&target)?;
        let mut copied = 0usize;
        for rel in self.list_files() {
            if !rel.ends_with(".json") {
                continue;
            }
            let src = self.dir.join(&rel);
            let dst = target.join(&rel);
            if let Some(p) = dst.parent() {
                fs::create_dir_all(p)?;
            }
            fs::copy(&src, &dst)?;
            copied += 1;
        }
        Ok(copied)
    }

    /// Bidirectionally merge local course resources (vocab + expressions + grammar_points)
    /// with the Git repository's resource JSONs.
    pub fn sync_resources_with_course(
        &self,
        bundle: &mut CourseBundle,
        lang: &str,
    ) -> Result<String, GitError> {
        // 1. vocab.json
        let vocab_path = self.dir.join("vocab.json");
        let mut git_vocab: Vec<turna_course_core::VocabEntry> = if vocab_path.is_file() {
            let raw = fs::read_to_string(&vocab_path)?;
            serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.get("words").cloned())
                .and_then(|w| serde_json::from_value(w).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut local_v_ids: HashSet<String> = bundle.vocab.iter().map(|v| v.id.clone()).collect();
        let (mut v_loc, mut v_git) = (0usize, 0usize);
        for w in &git_vocab {
            if !w.id.is_empty() && local_v_ids.insert(w.id.clone()) {
                bundle.vocab.push(w.clone());
                v_loc += 1;
            }
        }
        let mut git_v_ids: HashSet<String> = git_vocab.iter().map(|v| v.id.clone()).collect();
        for w in &bundle.vocab {
            if !w.id.is_empty() && git_v_ids.insert(w.id.clone()) {
                git_vocab.push(w.clone());
                v_git += 1;
            }
        }
        fs::write(
            &vocab_path,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&serde_json::json!({
                    "version": 1,
                    "language": lang,
                    "words": git_vocab,
                }))?
            ),
        )?;

        // 2. expressions.json
        let expr_path = self.dir.join("expressions.json");
        let mut git_exprs: Vec<turna_course_core::ExpressionEntry> = if expr_path.is_file() {
            let raw = fs::read_to_string(&expr_path)?;
            serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.get("expressions").cloned())
                .and_then(|w| serde_json::from_value(w).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut local_e_ids: HashSet<String> =
            bundle.expressions.iter().map(|e| e.id.clone()).collect();
        let (mut e_loc, mut e_git) = (0usize, 0usize);
        for e in &git_exprs {
            if !e.id.is_empty() && local_e_ids.insert(e.id.clone()) {
                bundle.expressions.push(e.clone());
                e_loc += 1;
            }
        }
        let mut git_e_ids: HashSet<String> = git_exprs.iter().map(|e| e.id.clone()).collect();
        for e in &bundle.expressions {
            if !e.id.is_empty() && git_e_ids.insert(e.id.clone()) {
                git_exprs.push(e.clone());
                e_git += 1;
            }
        }
        fs::write(
            &expr_path,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&serde_json::json!({
                    "version": 1,
                    "language": lang,
                    "expressions": git_exprs,
                }))?
            ),
        )?;

        // 3. grammar_points.json
        let gp_path = self.dir.join("grammar_points.json");
        let mut git_gps: Vec<turna_course_core::GrammarPoint> = if gp_path.is_file() {
            let raw = fs::read_to_string(&gp_path)?;
            serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.get("grammarPoints").cloned())
                .and_then(|w| serde_json::from_value(w).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut local_g_ids: HashSet<String> =
            bundle.grammar_points.iter().map(|g| g.id.clone()).collect();
        let (mut g_loc, mut g_git) = (0usize, 0usize);
        for g in &git_gps {
            if !g.id.is_empty() && local_g_ids.insert(g.id.clone()) {
                bundle.grammar_points.push(g.clone());
                g_loc += 1;
            }
        }
        let mut git_g_ids: HashSet<String> = git_gps.iter().map(|g| g.id.clone()).collect();
        for g in &bundle.grammar_points {
            if !g.id.is_empty() && git_g_ids.insert(g.id.clone()) {
                git_gps.push(g.clone());
                g_git += 1;
            }
        }
        fs::write(
            &gp_path,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&serde_json::json!({
                    "version": 1,
                    "language": lang,
                    "grammarPoints": git_gps,
                }))?
            ),
        )?;

        Ok(format!(
            "三表双向同步完成：vocab(+{v_loc}/+{v_git}) · expressions(+{e_loc}/+{e_git}) · grammar(+{g_loc}/+{g_git})"
        ))
    }
}
