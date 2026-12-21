//! Git library repository operations via system `git` CLI.
//!
//! Mirrors `retired-python-gui/src/backend/git_library.py`:
//! clone (with existing-repo pull fallback), status, ahead/behind, branch CRUD,
//! pull --ff-only with 3-way conflict strategies (Rebase / safe Stash+Pull+Pop / Abort),
//! single-file commit+push, commit log, soft/hard reset, revert, full-tree copy_to_assets,
//! non-destructive atomic 3-table resource sync, SSH key & OS Keyring HTTPS token injection,
//! timeout enforcement, and secret redaction.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use turna_course_core::{
    find_workspace_or_repo_root, write_json_atomic, CourseBundle, ExpressionEntry, GrammarPoint,
    VocabEntry,
};

use crate::credentials::{
    build_http_extraheader_config_with_lan, is_lan_http_url, load_https_token, redact_secrets,
};

#[derive(Debug, Error)]
pub enum GitError {
    #[error("Git 命令执行失败 ({cmd}): {stderr}")]
    CommandFailed { cmd: String, stderr: String },
    #[error("Git 命令超时（>{timeout_secs}s）: {cmd}")]
    Timeout { cmd: String, timeout_secs: u64 },
    #[error("目标目录已存在且非空：{target}（{file_count} 个文件）。请显式确认覆盖后再复制。")]
    TargetExists { target: PathBuf, file_count: usize },
    #[error("参数无效: {0}")]
    InvalidInput(String),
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
    redact_secrets(url, &[])
}

/// Persistent catalog of saved Git remotes (mirrors `git_remote_catalog.py`).
pub fn load_saved_remotes(catalog_path: &Path) -> Vec<SavedRemote> {
    let Ok(raw) = fs::read_to_string(catalog_path) else {
        return Vec::new();
    };
    let mut remotes = serde_json::from_str::<Vec<SavedRemote>>(&raw).unwrap_or_default();
    // Scrub any legacy plaintext URL credentials from older catalogs.
    for r in &mut remotes {
        r.url = redact_url_secrets(&r.url);
    }
    remotes
}

pub fn save_saved_remotes(catalog_path: &Path, remotes: &[SavedRemote]) -> Result<(), GitError> {
    let sanitized: Vec<SavedRemote> = remotes
        .iter()
        .map(|r| {
            let mut clean = r.clone();
            clean.url = redact_url_secrets(&clean.url);
            clean
        })
        .collect();
    write_json_atomic(catalog_path, &sanitized)
        .map_err(|e| GitError::InvalidInput(format!("保存远程目录失败: {e}")))
}

#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileStatus {
    /// Two-character status code (e.g. `"M "`, `" M"`, `"??"`, `"A "`, `"UU"`).
    pub code: String,
    /// Repository-relative path (or `"old -> new"` for renames/copies).
    pub path: String,
}

impl GitFileStatus {
    /// Format like a single line of `git status -s`.
    pub fn to_short_line(&self) -> String {
        format!("{} {}", self.code, self.path)
    }
}

/// Summary tuple `(current_branch, (ahead, behind), changed_files)` from `git status --porcelain=v2 --branch`.
pub type GitStatusSummary = (String, (usize, usize), Vec<GitFileStatus>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictStrategy {
    Rebase,
    StashPullPop,
    Abort,
}

#[derive(Debug, Clone)]
pub struct GitExecConfig {
    pub git_bin: String,
    pub ssh_key_path: String,
    pub timeout_secs: u64,
    /// Optional explicit HTTPS token (falls back to OS Keyring lookup per remote URL).
    pub https_token: Option<String>,
}

impl Default for GitExecConfig {
    fn default() -> Self {
        Self {
            git_bin: "git".to_string(),
            ssh_key_path: String::new(),
            timeout_secs: 120,
            https_token: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitRepo {
    pub dir: PathBuf,
    pub git_bin: String,
    pub exec_cfg: GitExecConfig,
}

fn run_git_command(
    cwd: Option<&Path>,
    cfg: &GitExecConfig,
    args: &[&str],
    remote_url: Option<&str>,
) -> Result<String, GitError> {
    let git_bin = if cfg.git_bin.trim().is_empty() {
        "git"
    } else {
        cfg.git_bin.trim()
    };

    let mut full_args: Vec<String> = Vec::new();
    let mut secret_values: Vec<String> = Vec::new();

    // Inject HTTPS (or private LAN HTTP) Bearer token from explicit override or OS Keyring
    let resolved_token = cfg
        .https_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| remote_url.and_then(|u| load_https_token(u).ok().flatten()));
    if let (Some(url), Some(tok)) = (remote_url, resolved_token) {
        let allow_http = is_lan_http_url(url);
        if let Some(extra) = build_http_extraheader_config_with_lan(url, &tok, allow_http) {
            full_args.push("-c".to_string());
            full_args.push(extra);
            secret_values.push(tok);
        }
    }
    for a in args {
        full_args.push((*a).to_string());
    }

    let mut cmd = Command::new(git_bin);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    cmd.args(&full_args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_ASKPASS", "")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if !cfg.ssh_key_path.trim().is_empty() {
        let escaped = cfg.ssh_key_path.trim().replace('"', "\\\"");
        cmd.env(
            "GIT_SSH_COMMAND",
            format!("ssh -i \"{escaped}\" -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new"),
        );
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn()?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe.take() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe.take() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let timeout = Duration::from_secs(cfg.timeout_secs.max(5));
    let started = Instant::now();
    const BACKOFF_MS: &[u64] = &[1, 2, 5, 15, 25];
    let mut poll_idx = 0usize;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
            let safe_cmd = redact_secrets(&format!("git {}", full_args.join(" ")), &secret_refs);
            return Err(GitError::Timeout {
                cmd: safe_cmd,
                timeout_secs: cfg.timeout_secs.max(5),
            });
        }
        let sleep_ms = BACKOFF_MS[poll_idx.min(BACKOFF_MS.len() - 1)];
        poll_idx = poll_idx.saturating_add(1);
        std::thread::sleep(Duration::from_millis(sleep_ms));
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();

    if status.success() {
        Ok(String::from_utf8_lossy(&stdout).trim().to_string())
    } else {
        let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
        let safe_cmd = redact_secrets(&format!("git {}", full_args.join(" ")), &secret_refs);
        let safe_err = redact_secrets(
            String::from_utf8_lossy(&stderr).trim(),
            &secret_refs,
        );
        Err(GitError::CommandFailed {
            cmd: safe_cmd,
            stderr: safe_err,
        })
    }
}

pub type SyncedResources = (Vec<VocabEntry>, Vec<ExpressionEntry>, Vec<GrammarPoint>, String);

impl GitRepo {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self::with_config(dir, GitExecConfig::default())
    }

    pub fn with_config(dir: impl AsRef<Path>, exec_cfg: GitExecConfig) -> Self {
        let git_bin = if exec_cfg.git_bin.trim().is_empty() {
            "git".to_string()
        } else {
            exec_cfg.git_bin.trim().to_string()
        };
        Self {
            dir: dir.as_ref().to_path_buf(),
            git_bin,
            exec_cfg,
        }
    }

    pub fn is_git_repo(&self) -> bool {
        self.dir.join(".git").exists()
    }

    fn effective_cfg(&self) -> GitExecConfig {
        let mut c = self.exec_cfg.clone();
        if !self.git_bin.trim().is_empty() {
            c.git_bin = self.git_bin.clone();
        }
        c
    }

    /// Return a cloned `GitRepo` with a one-shot HTTPS/LAN access token override so typing a token
    /// in the UI works immediately before saving to the OS Keyring.
    pub fn with_override_token(&self, override_token: Option<&str>) -> Self {
        let mut cloned = self.clone();
        if let Some(tok) = override_token.map(str::trim).filter(|s| !s.is_empty()) {
            cloned.exec_cfg.https_token = Some(tok.to_string());
        }
        cloned
    }

    pub fn run(&self, args: &[&str]) -> Result<String, GitError> {
        run_git_command(Some(&self.dir), &self.effective_cfg(), args, None)
    }

    pub fn run_network(&self, args: &[&str]) -> Result<String, GitError> {
        self.run_network_with_token(args, None)
    }

    /// Execute a network git command with an optional one-shot token override
    /// (takes precedence over OS Keyring without persisting to disk/keyring).
    pub fn run_network_with_token(
        &self,
        args: &[&str],
        override_token: Option<&str>,
    ) -> Result<String, GitError> {
        let origin = self.remote_origin_url();
        let mut cfg = self.effective_cfg();
        if let Some(tok) = override_token.map(str::trim).filter(|s| !s.is_empty()) {
            cfg.https_token = Some(tok.to_string());
        }
        run_git_command(Some(&self.dir), &cfg, args, origin.as_deref())
    }

    pub fn remote_origin_url(&self) -> Option<String> {
        self.run(&["remote", "get-url", "origin"])
            .ok()
            .filter(|s| !s.trim().is_empty())
    }

    pub fn clone_from(url: &str, target_dir: impl AsRef<Path>) -> Result<Self, GitError> {
        Self::clone_from_with_config(url, target_dir, GitExecConfig::default())
    }

    pub fn clone_from_with_token(
        url: &str,
        target_dir: impl AsRef<Path>,
        mut cfg: GitExecConfig,
        override_token: Option<&str>,
    ) -> Result<Self, GitError> {
        if let Some(tok) = override_token.map(str::trim).filter(|s| !s.is_empty()) {
            cfg.https_token = Some(tok.to_string());
        }
        Self::clone_from_with_config(url, target_dir, cfg)
    }

    pub fn clone_from_with_config(
        url: &str,
        target_dir: impl AsRef<Path>,
        cfg: GitExecConfig,
    ) -> Result<Self, GitError> {
        let trimmed_url = url.trim();
        if trimmed_url.is_empty() || trimmed_url.starts_with('-') {
            return Err(GitError::InvalidInput(format!(
                "无效的远程 URL：{trimmed_url:?}"
            )));
        }
        let target = target_dir.as_ref();
        // If already a git repo at target_dir, gracefully fall back to `pull --ff-only`
        if target.join(".git").exists() {
            let repo = Self::with_config(target, cfg);
            let _ = repo.pull_ff_only()?;
            return Ok(repo);
        }
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        let target_str = target.to_string_lossy().to_string();
        let _ = run_git_command(
            None,
            &cfg,
            &["clone", "--", trimmed_url, &target_str],
            Some(trimmed_url),
        )?;
        Ok(Self::with_config(target, cfg))
    }

    pub fn current_branch(&self) -> Result<String, GitError> {
        self.run(&["rev-parse", "--abbrev-ref", "HEAD"])
    }

    /// Return `(ahead, behind)` commits relative to upstream `@{u}`. Returns `(0, 0)` if no upstream.
    pub fn ahead_behind(&self) -> (usize, usize) {
        let Ok(out) = self.run(&["rev-list", "--left-right", "--count", "HEAD...@{u}"]) else {
            return (0, 0);
        };
        let mut parts = out.split_whitespace();
        let ahead = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let behind = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        (ahead, behind)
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
        let n = name.trim();
        if n.is_empty() || n.starts_with('-') {
            return Err(GitError::InvalidInput(format!("非法分支名: {n:?}")));
        }
        self.run(&["checkout", "-b", n])
    }

    pub fn checkout_branch(&self, name: &str) -> Result<String, GitError> {
        let n = name.trim();
        if n.is_empty() || n.starts_with('-') {
            return Err(GitError::InvalidInput(format!("非法分支名: {n:?}")));
        }
        self.run(&["checkout", n])
    }

    pub fn delete_branch(&self, name: &str) -> Result<String, GitError> {
        let n = name.trim();
        if n.is_empty() || n.starts_with('-') {
            return Err(GitError::InvalidInput(format!("非法分支名: {n:?}")));
        }
        self.run(&["branch", "-d", n])
    }

    pub fn status_short(&self) -> Result<String, GitError> {
        self.run(&["status", "-s"])
    }

    /// Fetch `(current_branch, (ahead, behind), changed_files)` in a single
    /// `git status --porcelain=v2 --branch` invocation (replaces 3 separate `git` spawns).
    pub fn status_summary(&self) -> Result<GitStatusSummary, GitError> {
        let out = self.run(&["status", "--porcelain=v2", "--branch"])?;
        Ok(parse_porcelain_v2_branch(&out))
    }

    pub fn diff_stat_head(&self) -> Result<String, GitError> {
        self.run(&["diff", "--stat", "HEAD"])
    }

    pub fn pull_ff_only(&self) -> Result<String, GitError> {
        self.run_network(&["pull", "--ff-only"])
    }

    pub fn pull_ff_only_with_token(&self, override_token: Option<&str>) -> Result<String, GitError> {
        self.run_network_with_token(&["pull", "--ff-only"], override_token)
    }

    pub fn pull_rebase(&self) -> Result<String, GitError> {
        self.run_network(&["pull", "--rebase"])
    }

    pub fn pull_rebase_with_token(&self, override_token: Option<&str>) -> Result<String, GitError> {
        self.run_network_with_token(&["pull", "--rebase"], override_token)
    }

    pub fn resolve_pull_conflict(&self, strategy: ConflictStrategy) -> Result<String, GitError> {
        match strategy {
            ConflictStrategy::Rebase => self.pull_rebase(),
            ConflictStrategy::StashPullPop => {
                let dirty = !self.status_short()?.trim().is_empty();
                let mut stashed = false;
                if dirty {
                    let out =
                        self.run(&["stash", "push", "-u", "-m", "turna-gui-auto-stash"])?;
                    stashed = !out.contains("No local changes to save");
                }
                let pull_out = self.pull_rebase()?;
                if stashed {
                    let pop_out = self.run(&["stash", "pop"])?;
                    Ok(format!("{pull_out}\n{pop_out}"))
                } else {
                    Ok(pull_out)
                }
            }
            ConflictStrategy::Abort => {
                let _ = self.run(&["rebase", "--abort"]);
                let _ = self.run(&["merge", "--abort"]);
                Ok("已放弃本次拉取/合并".to_string())
            }
        }
    }

    pub fn commit_and_push(&self, message: &str) -> Result<String, GitError> {
        self.commit_and_push_with_token(message, None)
    }

    pub fn commit_and_push_with_token(
        &self,
        message: &str,
        override_token: Option<&str>,
    ) -> Result<String, GitError> {
        let _ = self.run(&["add", "-A"])?;
        let status = self.status_short()?;
        if !status.is_empty() {
            let _ = self.run(&["commit", "-m", message])?;
        }
        self.run_network_with_token(&["push"], override_token)
    }

    /// Stage, commit, and push ONLY `rel_path` without touching unrelated working-tree modifications.
    pub fn commit_and_push_file(&self, rel_path: &str, message: &str) -> Result<String, GitError> {
        let _ = self.run(&["add", "--", rel_path])?;
        let staged = self.run(&["diff", "--cached", "--name-only", "--", rel_path])?;
        if !staged.trim().is_empty() {
            let _ = self.run(&["commit", "-m", message, "--", rel_path])?;
        }
        if let Some(origin) = self.remote_origin_url() {
            run_git_command(
                Some(&self.dir),
                &self.effective_cfg(),
                &["push"],
                Some(&origin),
            )
        } else {
            Ok("已提交到本地仓库（未配置远端 origin）".to_string())
        }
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
        let h = hash.trim();
        if h.is_empty() || h.starts_with('-') {
            return Err(GitError::InvalidInput(format!("非法提交哈希: {h:?}")));
        }
        self.run(&["reset", if hard { "--hard" } else { "--soft" }, h])
    }

    pub fn revert_commit(&self, hash: &str) -> Result<String, GitError> {
        let h = hash.trim();
        if h.is_empty() || h.starts_with('-') {
            return Err(GitError::InvalidInput(format!("非法提交哈希: {h:?}")));
        }
        self.run(&["revert", "--no-edit", h])
    }

    pub fn fetch(&self) -> Result<String, GitError> {
        self.run_network(&["fetch", "--all", "--prune"])
    }

    pub fn fetch_with_token(&self, override_token: Option<&str>) -> Result<String, GitError> {
        self.run_network_with_token(&["fetch", "--all", "--prune"], override_token)
    }

    /// List relative file paths inside the cloned repository (excluding `.git/`, backups, and editor scratch files).
    pub fn list_files(&self) -> Vec<String> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                if name == ".git" || name == ".backups" || name == ".turna-backup" {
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

    /// Copy the full course tree (JSON + `media/` + `sections/` + manifests) from this cloned repo
    /// into `assets_courses_dir/<dir_name>/`, validating `dir_name` and `index.json` presence,
    /// while skipping `.git/` and collaboration scratch files.
    pub fn copy_to_assets(
        &self,
        assets_courses_dir: &Path,
        lang_code: &str,
    ) -> Result<usize, GitError> {
        let code = lang_code.trim();
        if code.is_empty()
            || code.contains('/')
            || code.contains('\\')
            || code.contains("..")
            || code.contains(':')
        {
            return Err(GitError::InvalidInput(format!(
                "目标目录名非法：{code:?}"
            )));
        }
        if !self.dir.join("index.json").is_file() {
            return Err(GitError::InvalidInput(
                "当前 Git 仓库根目录缺少 index.json，不是有效的课程目录".to_string(),
            ));
        }
        let target = assets_courses_dir.join(code);
        fs::create_dir_all(&target)?;
        let mut copied = 0usize;
        for rel in self.list_files() {
            if rel.starts_with(".collaboration_memo")
                || rel.starts_with(".preview_")
                || rel.starts_with(".git")
            {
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

    /// Copy this repository into `<assets_repo_root>/assets/courses/<lang_code>`, failing with
    /// [`GitError::TargetExists`] when the target directory already exists and is non-empty and
    /// `overwrite == false` (matching `git_library.py:705-744`).
    pub fn copy_to_assets_checked(
        &self,
        assets_repo_root: Option<&Path>,
        lang_code: &str,
        overwrite: bool,
    ) -> Result<PathBuf, GitError> {
        copy_to_assets_checked(&self.dir, assets_repo_root, lang_code, overwrite)
    }

    /// Non-destructively and atomically merge local resource tables (`vocab`, `expressions`,
    /// `grammar_points`) with this Git repository's resource JSONs WITHOUT requiring or mutating
    /// any section/unit/lesson state.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_resources_tables(
        &self,
        local_vocab: &[VocabEntry],
        local_expressions: &[ExpressionEntry],
        local_grammar: &[GrammarPoint],
        lang: &str,
        vocab_version: u32,
        expressions_version: u32,
        grammar_version: u32,
    ) -> Result<SyncedResources, GitError> {
        let mut merged_vocab = local_vocab.to_vec();
        let mut merged_exprs = local_expressions.to_vec();
        let mut merged_grammar = local_grammar.to_vec();

        // 1. vocab.json
        let vocab_path = self.dir.join("vocab.json");
        let (mut vocab_wrapper, mut git_vocab) = read_resource_wrapper::<VocabEntry>(
            &vocab_path,
            "words",
            lang,
            vocab_version,
        )?;
        let mut local_v_ids: HashSet<String> = merged_vocab.iter().map(|v| v.id.clone()).collect();
        let (mut v_loc, mut v_git) = (0usize, 0usize);
        for w in &git_vocab {
            if !w.id.is_empty() && local_v_ids.insert(w.id.clone()) {
                merged_vocab.push(w.clone());
                v_loc += 1;
            }
        }
        let mut git_v_ids: HashSet<String> = git_vocab.iter().map(|v| v.id.clone()).collect();
        for w in &merged_vocab {
            if !w.id.is_empty() && git_v_ids.insert(w.id.clone()) {
                git_vocab.push(w.clone());
                v_git += 1;
            }
        }
        vocab_wrapper.insert("words".to_string(), serde_json::to_value(&git_vocab)?);
        write_json_atomic(&vocab_path, &Value::Object(vocab_wrapper))
            .map_err(|e| GitError::InvalidInput(format!("写入 vocab.json 失败: {e}")))?;

        // 2. expressions.json
        let expr_path = self.dir.join("expressions.json");
        let (mut expr_wrapper, mut git_exprs) = read_resource_wrapper::<ExpressionEntry>(
            &expr_path,
            "expressions",
            lang,
            expressions_version,
        )?;
        let mut local_e_ids: HashSet<String> = merged_exprs.iter().map(|e| e.id.clone()).collect();
        let (mut e_loc, mut e_git) = (0usize, 0usize);
        for e in &git_exprs {
            if !e.id.is_empty() && local_e_ids.insert(e.id.clone()) {
                merged_exprs.push(e.clone());
                e_loc += 1;
            }
        }
        let mut git_e_ids: HashSet<String> = git_exprs.iter().map(|e| e.id.clone()).collect();
        for e in &merged_exprs {
            if !e.id.is_empty() && git_e_ids.insert(e.id.clone()) {
                git_exprs.push(e.clone());
                e_git += 1;
            }
        }
        expr_wrapper.insert("expressions".to_string(), serde_json::to_value(&git_exprs)?);
        write_json_atomic(&expr_path, &Value::Object(expr_wrapper))
            .map_err(|e| GitError::InvalidInput(format!("写入 expressions.json 失败: {e}")))?;

        // 3. grammar_points.json
        let gp_path = self.dir.join("grammar_points.json");
        let (mut gp_wrapper, mut git_gps) = read_resource_wrapper::<GrammarPoint>(
            &gp_path,
            "grammarPoints",
            lang,
            grammar_version,
        )?;
        let mut local_g_ids: HashSet<String> =
            merged_grammar.iter().map(|g| g.id.clone()).collect();
        let (mut g_loc, mut g_git) = (0usize, 0usize);
        for g in &git_gps {
            if !g.id.is_empty() && local_g_ids.insert(g.id.clone()) {
                merged_grammar.push(g.clone());
                g_loc += 1;
            }
        }
        let mut git_g_ids: HashSet<String> = git_gps.iter().map(|g| g.id.clone()).collect();
        for g in &merged_grammar {
            if !g.id.is_empty() && git_g_ids.insert(g.id.clone()) {
                git_gps.push(g.clone());
                g_git += 1;
            }
        }
        gp_wrapper.insert("grammarPoints".to_string(), serde_json::to_value(&git_gps)?);
        write_json_atomic(&gp_path, &Value::Object(gp_wrapper))
            .map_err(|e| GitError::InvalidInput(format!("写入 grammar_points.json 失败: {e}")))?;

        let msg = format!(
            "三表双向同步完成：vocab(+{v_loc}/+{v_git}) · expressions(+{e_loc}/+{e_git}) · grammar(+{g_loc}/+{g_git})"
        );
        Ok((merged_vocab, merged_exprs, merged_grammar, msg))
    }

    /// Non-destructively and atomically merge local course resources (vocab + expressions +
    /// grammar_points) with the Git repository's resource JSONs, preserving file-level metadata
    /// (`version`, `language`, extra fields) and failing cleanly on corrupt JSON.
    pub fn sync_resources_with_course(
        &self,
        bundle: &mut CourseBundle,
        lang: &str,
    ) -> Result<String, GitError> {
        let (vocab, exprs, grammar, msg) = self.sync_resources_tables(
            &bundle.vocab,
            &bundle.expressions,
            &bundle.grammar_points,
            lang,
            bundle.vocab_version,
            bundle.expressions_version,
            bundle.grammar_version.unwrap_or(1),
        )?;
        bundle.vocab = vocab;
        bundle.expressions = exprs;
        bundle.grammar_points = grammar;
        Ok(msg)
    }
}

fn parse_porcelain_v2_branch(output: &str) -> GitStatusSummary {
    let mut branch = String::new();
    let mut ahead_behind = (0usize, 0usize);
    let mut files = Vec::new();

    for line in output.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            let h = head.trim();
            branch = if h == "(detached)" {
                "HEAD".to_string()
            } else {
                h.to_string()
            };
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            let mut parts = ab.split_whitespace();
            let ahead = parts
                .next()
                .and_then(|s| s.strip_prefix('+'))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let behind = parts
                .next()
                .and_then(|s| s.strip_prefix('-'))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            ahead_behind = (ahead, behind);
        } else if line.starts_with("1 ") {
            let mut it = line.splitn(9, ' ');
            let _tag = it.next();
            if let Some(xy) = it.next() {
                if let Some(path) = it.nth(6) {
                    files.push(GitFileStatus {
                        code: xy.replace('.', " "),
                        path: path.to_string(),
                    });
                }
            }
        } else if line.starts_with("2 ") {
            let mut it = line.splitn(10, ' ');
            let _tag = it.next();
            if let Some(xy) = it.next() {
                if let Some(path_pair) = it.nth(7) {
                    let display = match path_pair.split_once('\t') {
                        Some((new_p, orig_p)) => format!("{orig_p} -> {new_p}"),
                        None => path_pair.to_string(),
                    };
                    files.push(GitFileStatus {
                        code: xy.replace('.', " "),
                        path: display,
                    });
                }
            }
        } else if line.starts_with("u ") {
            let mut it = line.splitn(11, ' ');
            let _tag = it.next();
            if let Some(xy) = it.next() {
                if let Some(path) = it.nth(8) {
                    files.push(GitFileStatus {
                        code: xy.to_string(),
                        path: path.to_string(),
                    });
                }
            }
        } else if let Some(path) = line.strip_prefix("? ") {
            files.push(GitFileStatus {
                code: "??".to_string(),
                path: path.to_string(),
            });
        }
    }

    if branch.is_empty() {
        branch = "HEAD".to_string();
    }
    (branch, ahead_behind, files)
}

fn count_files_recursive(dir: &Path) -> usize {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut count = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += count_files_recursive(&path);
        } else if path.is_file() {
            count += 1;
        }
    }
    count
}

/// Copy a course repository into `<assets_repo_root>/assets/courses/<lang_code>`.
///
/// Honors an explicit `assets_repo_root` (e.g. from `settings.git_assets_repo_root`) or auto-detects
/// the Flutter workspace root. If the destination directory already exists and is non-empty and
/// `overwrite == false`, returns [`GitError::TargetExists`] listing the existing file count
/// (matching `git_library.py:727-732`).
pub fn copy_to_assets_checked(
    repo_dir: &Path,
    assets_repo_root: Option<&Path>,
    lang_code: &str,
    overwrite: bool,
) -> Result<PathBuf, GitError> {
    let code = lang_code.trim();
    if code.is_empty() {
        return Err(GitError::InvalidInput(
            "缺少语言代码，无法确定 assets 目标目录。".to_string(),
        ));
    }
    if !code
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(GitError::InvalidInput(format!(
            "非法语言代码：{code:?}（只允许字母、数字、-、_）"
        )));
    }
    if !repo_dir.join("index.json").is_file() {
        return Err(GitError::InvalidInput(format!(
            "源目录不是有效课程仓库（缺少 index.json）：{}",
            repo_dir.display()
        )));
    }

    let resolved_root = assets_repo_root
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| find_workspace_or_repo_root(repo_dir))
        .ok_or_else(|| {
            GitError::InvalidInput(
                "未找到 Flutter 仓库根目录（缺少 assets/courses），请在设置中指定 assets_repo_root"
                    .to_string(),
            )
        })?;
    let assets_courses_dir = resolved_root.join("assets").join("courses");
    let target = assets_courses_dir.join(code);

    if target.is_dir() {
        let is_nonempty = fs::read_dir(&target).is_ok_and(|mut rd| rd.next().is_some());
        if is_nonempty && !overwrite {
            let file_count = count_files_recursive(&target);
            return Err(GitError::TargetExists { target, file_count });
        }
    }

    let repo = GitRepo::new(repo_dir);
    let _ = repo.copy_to_assets(&assets_courses_dir, code)?;
    Ok(target)
}

/// Sync ONLY the three resource tables (`vocab.json`, `expressions.json`, `grammar_points.json`)
/// between `local_dir` and `repo_dir`, writing merged tables to `repo_dir` and returning the merged
/// vectors so the GUI can apply them onto the live `CourseBundle` without overwriting concurrent
/// section/unit/lesson edits.
pub fn sync_resources_tables_only(
    local_dir: &Path,
    repo_dir: &Path,
) -> Result<SyncedResources, GitError> {
    let lang = fs::read_to_string(local_dir.join("index.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("language").and_then(Value::as_str).map(ToString::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "tr".to_string());

    let (v_wrap, local_vocab) =
        read_resource_wrapper::<VocabEntry>(&local_dir.join("vocab.json"), "words", &lang, 1)?;
    let (e_wrap, local_exprs) = read_resource_wrapper::<ExpressionEntry>(
        &local_dir.join("expressions.json"),
        "expressions",
        &lang,
        1,
    )?;
    let (g_wrap, local_grammar) = read_resource_wrapper::<GrammarPoint>(
        &local_dir.join("grammar_points.json"),
        "grammarPoints",
        &lang,
        1,
    )?;

    let v_ver = v_wrap.get("version").and_then(Value::as_u64).unwrap_or(1) as u32;
    let e_ver = e_wrap.get("version").and_then(Value::as_u64).unwrap_or(1) as u32;
    let g_ver = g_wrap.get("version").and_then(Value::as_u64).unwrap_or(1) as u32;

    let repo = GitRepo::new(repo_dir);
    repo.sync_resources_tables(
        &local_vocab,
        &local_exprs,
        &local_grammar,
        &lang,
        v_ver,
        e_ver,
        g_ver,
    )
}

/// Merge synced resource tables onto a live `CourseBundle` WITHOUT touching `bundle.sections` or
/// `bundle.index` (and preserving any concurrent local additions to the three resource tables).
/// Returns `(added_vocab, added_expressions, added_grammar)`.
pub fn merge_resources_only_into_bundle(
    bundle: &mut CourseBundle,
    vocab: Vec<VocabEntry>,
    expressions: Vec<ExpressionEntry>,
    grammar_points: Vec<GrammarPoint>,
) -> (usize, usize, usize) {
    let mut v_ids: HashSet<String> = bundle.vocab.iter().map(|v| v.id.clone()).collect();
    let mut v_added = 0usize;
    for w in vocab {
        if !w.id.is_empty() && v_ids.insert(w.id.clone()) {
            bundle.vocab.push(w);
            v_added += 1;
        }
    }
    let mut e_ids: HashSet<String> = bundle.expressions.iter().map(|e| e.id.clone()).collect();
    let mut e_added = 0usize;
    for e in expressions {
        if !e.id.is_empty() && e_ids.insert(e.id.clone()) {
            bundle.expressions.push(e);
            e_added += 1;
        }
    }
    let mut g_ids: HashSet<String> = bundle.grammar_points.iter().map(|g| g.id.clone()).collect();
    let mut g_added = 0usize;
    for g in grammar_points {
        if !g.id.is_empty() && g_ids.insert(g.id.clone()) {
            bundle.grammar_points.push(g);
            g_added += 1;
        }
    }
    (v_added, e_added, g_added)
}

fn read_resource_wrapper<T: for<'de> Deserialize<'de>>(
    path: &Path,
    array_key: &str,
    default_lang: &str,
    default_version: u32,
) -> Result<(Map<String, Value>, Vec<T>), GitError> {
    if !path.is_file() {
        let mut map = Map::new();
        map.insert("version".to_string(), Value::from(default_version.max(1)));
        map.insert("language".to_string(), Value::String(default_lang.to_string()));
        return Ok((map, Vec::new()));
    }
    let raw = fs::read_to_string(path)?;
    let val: Value = serde_json::from_str(&raw)?;
    let mut map = val.as_object().cloned().ok_or_else(|| {
        GitError::InvalidInput(format!(
            "{} 顶层必须是 JSON 对象",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("json")
        ))
    })?;
    let items_val = map
        .remove(array_key)
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let items: Vec<T> = serde_json::from_value(items_val)?;
    map.entry("version".to_string())
        .or_insert_with(|| Value::from(default_version.max(1)));
    map.entry("language".to_string())
        .or_insert_with(|| Value::String(default_lang.to_string()));
    Ok((map, items))
}
