//! Git library repository operations via system `git` CLI.
//!
//! Mirrors `tool/gui/src/backend/git_library.py`:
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
use turna_course_core::{write_json_atomic, CourseBundle};

use crate::credentials::{build_http_extraheader_config, load_https_token, redact_secrets};

#[derive(Debug, Error)]
pub enum GitError {
    #[error("Git 命令执行失败 ({cmd}): {stderr}")]
    CommandFailed { cmd: String, stderr: String },
    #[error("Git 命令超时（>{timeout_secs}s）: {cmd}")]
    Timeout { cmd: String, timeout_secs: u64 },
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
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_saved_remotes(catalog_path: &Path, remotes: &[SavedRemote]) -> Result<(), GitError> {
    write_json_atomic(catalog_path, &remotes)
        .map_err(|e| GitError::InvalidInput(format!("保存远程目录失败: {e}")))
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

    // Inject HTTPS Bearer token from explicit config or OS Keyring when talking to an HTTP(S) remote
    let resolved_token = cfg.https_token.clone().or_else(|| {
        remote_url
            .and_then(|u| load_https_token(u).ok().flatten())
    });
    if let (Some(url), Some(tok)) = (remote_url, resolved_token) {
        if let Some(extra) = build_http_extraheader_config(url, &tok) {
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
            format!("ssh -i \"{escaped}\" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new"),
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
        std::thread::sleep(Duration::from_millis(25));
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

    pub fn run(&self, args: &[&str]) -> Result<String, GitError> {
        run_git_command(Some(&self.dir), &self.effective_cfg(), args, None)
    }

    pub fn run_network(&self, args: &[&str]) -> Result<String, GitError> {
        let origin = self.remote_origin_url();
        run_git_command(
            Some(&self.dir),
            &self.effective_cfg(),
            args,
            origin.as_deref(),
        )
    }

    pub fn remote_origin_url(&self) -> Option<String> {
        self.run(&["remote", "get-url", "origin"])
            .ok()
            .filter(|s| !s.trim().is_empty())
    }

    pub fn clone_from(url: &str, target_dir: impl AsRef<Path>) -> Result<Self, GitError> {
        Self::clone_from_with_config(url, target_dir, GitExecConfig::default())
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

    pub fn diff_stat_head(&self) -> Result<String, GitError> {
        self.run(&["diff", "--stat", "HEAD"])
    }

    pub fn pull_ff_only(&self) -> Result<String, GitError> {
        self.run_network(&["pull", "--ff-only"])
    }

    pub fn pull_rebase(&self) -> Result<String, GitError> {
        self.run_network(&["pull", "--rebase"])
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
        let _ = self.run(&["add", "-A"])?;
        let status = self.status_short()?;
        if !status.is_empty() {
            let _ = self.run(&["commit", "-m", message])?;
        }
        self.run_network(&["push"])
    }

    /// Stage, commit, and push ONLY `rel_path` without touching unrelated working-tree modifications.
    pub fn commit_and_push_file(&self, rel_path: &str, message: &str) -> Result<String, GitError> {
        let _ = self.run(&["add", "--", rel_path])?;
        let staged = self.run(&["diff", "--cached", "--name-only", "--", rel_path])?;
        if !staged.trim().is_empty() {
            let _ = self.run(&["commit", "-m", message, "--", rel_path])?;
        }
        if self.remote_origin_url().is_some() {
            self.run_network(&["push"])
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

    /// Non-destructively and atomically merge local course resources (vocab + expressions +
    /// grammar_points) with the Git repository's resource JSONs, preserving file-level metadata
    /// (`version`, `language`, extra fields) and failing cleanly on corrupt JSON.
    pub fn sync_resources_with_course(
        &self,
        bundle: &mut CourseBundle,
        lang: &str,
    ) -> Result<String, GitError> {
        // 1. vocab.json
        let vocab_path = self.dir.join("vocab.json");
        let (mut vocab_wrapper, mut git_vocab) =
            read_resource_wrapper::<turna_course_core::VocabEntry>(
                &vocab_path,
                "words",
                lang,
                bundle.vocab_version,
            )?;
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
        vocab_wrapper.insert("words".to_string(), serde_json::to_value(&git_vocab)?);
        write_json_atomic(&vocab_path, &Value::Object(vocab_wrapper))
            .map_err(|e| GitError::InvalidInput(format!("写入 vocab.json 失败: {e}")))?;

        // 2. expressions.json
        let expr_path = self.dir.join("expressions.json");
        let (mut expr_wrapper, mut git_exprs) =
            read_resource_wrapper::<turna_course_core::ExpressionEntry>(
                &expr_path,
                "expressions",
                lang,
                bundle.expressions_version,
            )?;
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
        expr_wrapper.insert("expressions".to_string(), serde_json::to_value(&git_exprs)?);
        write_json_atomic(&expr_path, &Value::Object(expr_wrapper))
            .map_err(|e| GitError::InvalidInput(format!("写入 expressions.json 失败: {e}")))?;

        // 3. grammar_points.json
        let gp_path = self.dir.join("grammar_points.json");
        let (mut gp_wrapper, mut git_gps) =
            read_resource_wrapper::<turna_course_core::GrammarPoint>(
                &gp_path,
                "grammarPoints",
                lang,
                bundle.grammar_version.unwrap_or(1),
            )?;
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
        gp_wrapper.insert("grammarPoints".to_string(), serde_json::to_value(&git_gps)?);
        write_json_atomic(&gp_path, &Value::Object(gp_wrapper))
            .map_err(|e| GitError::InvalidInput(format!("写入 grammar_points.json 失败: {e}")))?;

        Ok(format!(
            "三表双向同步完成：vocab(+{v_loc}/+{v_git}) · expressions(+{e_loc}/+{e_git}) · grammar(+{g_loc}/+{g_git})"
        ))
    }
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
