//! Git Resource Library view (4th tab in Resources):
//! - Async background Git worker for ALL commands including refresh, sync_resources, copy_to_assets
//! - Wires AppSettings (`git_bin`, `git_clone_root`, `git_default_lan_port`, `git_ssh_key_path`)
//! - OS Keyring HTTPS token management (save / clear per remote origin)
//! - Ahead/Behind indicator, auto-save before push + Push diff confirmation modal
//! - Auto-reload open course after pull/branch switch/reset/revert + unsaved-guard open action
//! - Saved Remotes catalog (upsert, edit, double-click connect, auto `last_synced_at`)
//! - Branches & History (Soft Reset, Hard Reset, Revert, destructive confirmation modals)
//! - Collapsible directory-tree Repository File Browser
//! - LAN Smart HTTP server (cached IPs, 1s live refresh while running, writable push support)
//! - Threaded Team Memo Board (locked system username, tree threading, top-level 20/page pagination)

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use chrono::Local;
use egui::{Key, RichText, ScrollArea, TextEdit, Ui};
use tokio::runtime::Runtime;
use turna_course_core::{
    CourseStore, ExpressionEntry, GrammarPoint, NativeCourseValidator, VocabEntry,
};
use turna_git::{
    build_memo_threads, copy_to_assets_checked, current_system_username, delete_https_token,
    delete_memo_and_sync, edit_memo_and_sync, get_local_ips, load_memos, load_saved_remotes,
    merge_resources_only_into_bundle, post_memo_and_sync, redact_url_secrets, save_saved_remotes,
    start_lan_share, store_https_token, CommitInfo, ConflictStrategy, GitError, GitExecConfig,
    GitRepo, LanShareConfig, LanShareHandle, MemoEntry, MemoThreadNode, SavedRemote,
};

use crate::settings::AppSettings;
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitLibraryAction {
    None,
    /// Route opening a course directory through the app's 3-way unsaved-changes guard.
    RequestOpenCourse(PathBuf),
    /// Reload the currently open course from disk after Git mutated its files.
    ReloadOpenCourse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitSubTab {
    #[default]
    Sync,
    Remotes,
    Branches,
    Files,
    LanShare,
    Memo,
}

struct GitRepoSnapshot {
    current_branch: String,
    ahead_behind: (usize, usize),
    branches: Vec<String>,
    status_short: String,
    diff_stat: String,
    commits: Vec<CommitInfo>,
    repo_files: Vec<String>,
    memos: Vec<MemoEntry>,
}

enum GitJobDone {
    Command {
        ok: bool,
        message: String,
        refresh_repo: bool,
        open_dir: Option<PathBuf>,
        pull_conflict: bool,
        mutated_worktree: bool,
        synced_remote: bool,
    },
    Refreshed(GitRepoSnapshot),
    ResourcesSynced {
        ok: bool,
        message: String,
        synced_tables: Option<(Vec<VocabEntry>, Vec<ExpressionEntry>, Vec<GrammarPoint>)>,
    },
    AssetsTargetExists {
        target: PathBuf,
        file_count: usize,
        lang: String,
    },
}

#[derive(Debug, Clone)]
enum PendingConfirm {
    PushConfirm { message: String },
    SoftReset { hash: String, subject: String },
    HardReset { hash: String, subject: String },
    DeleteBranch { name: String },
    DeleteMemo { id: String, preview: String },
    OverwriteAssets {
        target: PathBuf,
        file_count: usize,
        lang: String,
    },
}

enum LanJobDone {
    Started {
        handle: LanShareHandle,
        ips: Vec<String>,
    },
    Failed(String),
}

enum FlatFileRow {
    Dir {
        depth: usize,
        id: String,
        name: String,
        open: bool,
        child_count: usize,
    },
    File {
        depth: usize,
        name: String,
        full_rel: String,
        is_index_json: bool,
    },
}

type FileViewerResult = (String, Result<String, String>);

pub struct GitLibraryState {
    pub sub_tab: GitSubTab,
    pub remote_url: String,
    pub remote_name: String,
    pub local_dir: String,
    pub https_token_input: String,
    pub commit_message: String,
    pub new_branch_name: String,
    pub current_branch: String,
    pub ahead_behind: (usize, usize),
    pub branches: Vec<String>,
    pub status_short: String,
    pub diff_stat: String,
    pub commits: Vec<CommitInfo>,
    pub repo_files: Vec<String>,
    pub file_filter: String,
    pub pull_conflict: bool,

    // Confirmation dialog state
    pending_confirm: Option<PendingConfirm>,

    // Saved remotes catalog
    pub remotes_catalog_path: PathBuf,
    pub saved_remotes: Vec<SavedRemote>,
    pub remotes_loaded: bool,
    last_lan_settings_sig: Option<(u16, String, String, String)>,
    pub assets_lang_override: String,
    pub viewing_file: Option<(String, String)>,
    file_viewer_rx: Option<mpsc::Receiver<FileViewerResult>>,

    // Async worker
    pub running: bool,
    rx: Option<mpsc::Receiver<GitJobDone>>,
    repaint_ctx: Option<egui::Context>,

    // LAN share
    pub lan_cfg: LanShareConfig,
    pub lan_allowed_ips_input: String,
    pub cached_local_ips: Vec<String>,
    pub lan_handle: Option<LanShareHandle>,
    lan_starting: bool,
    lan_rx: Option<mpsc::Receiver<LanJobDone>>,
    ips_fetching: bool,
    ips_rx: Option<mpsc::Receiver<Vec<String>>>,

    // Memo (author is locked to OS username to prevent spoofing)
    pub memo_author: String,
    pub memo_input: String,
    pub memo_reply_to: Option<String>,
    pub memo_edit_id: Option<String>,
    pub memo_edit_draft: String,
    pub memo_search: String,
    pub memo_page: usize,
    pub memos: Vec<MemoEntry>,

    pub feedback: Option<(bool, String)>,

    // Cached disk probes (eliminates per-frame is_git_repo / is_file / canonicalize syscalls)
    probe_rev: u64,
    probe_cache_valid: bool,
    probe_cached_local_dir: String,
    probe_cached_course_dir: Option<PathBuf>,
    probe_cached_rev: u64,
    cached_is_git_repo: bool,
    cached_has_index_json: bool,
    cached_repo_matches_open_course: bool,

    // Cached file tree & virtualized flattened rows
    repo_files_rev: u64,
    file_tree_valid: bool,
    file_tree_cached_rev: u64,
    file_tree_cached_len: usize,
    file_tree_cached_filter: String,
    cached_file_tree: FileTreeNode,
    dir_open_overrides: HashMap<String, bool>,
    dir_toggle_rev: u64,
    flat_rows_cached_rev: (u64, u64),
    flat_rows_valid: bool,
    flat_file_rows: Vec<FlatFileRow>,

    // Cached memo thread forest
    memos_rev: u64,
    memo_cache_valid: bool,
    memo_cache_rev: u64,
    memo_cache_len: usize,
    memo_cache_search: String,
    cached_memo_roots: Vec<MemoThreadNode>,
}

impl Default for GitLibraryState {
    fn default() -> Self {
        let data_root = directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".turna_var"));
        Self {
            sub_tab: GitSubTab::Sync,
            remote_url: String::new(),
            remote_name: String::new(),
            local_dir: String::new(),
            https_token_input: String::new(),
            commit_message: "chore: update course resources".to_string(),
            new_branch_name: String::new(),
            current_branch: String::new(),
            ahead_behind: (0, 0),
            branches: Vec::new(),
            status_short: String::new(),
            diff_stat: String::new(),
            commits: Vec::new(),
            repo_files: Vec::new(),
            file_filter: String::new(),
            pull_conflict: false,
            pending_confirm: None,
            remotes_catalog_path: data_root.join("git_remotes.json"),
            saved_remotes: Vec::new(),
            remotes_loaded: false,
            last_lan_settings_sig: None,
            assets_lang_override: String::new(),
            viewing_file: None,
            file_viewer_rx: None,
            running: false,
            rx: None,
            repaint_ctx: None,
            lan_cfg: LanShareConfig::default(),
            lan_allowed_ips_input: String::new(),
            cached_local_ips: Vec::new(),
            lan_handle: None,
            lan_starting: false,
            lan_rx: None,
            ips_fetching: false,
            ips_rx: None,
            memo_author: current_system_username(),
            memo_input: String::new(),
            memo_reply_to: None,
            memo_edit_id: None,
            memo_edit_draft: String::new(),
            memo_search: String::new(),
            memo_page: 0,
            memos: Vec::new(),
            feedback: None,
            probe_rev: 0,
            probe_cache_valid: false,
            probe_cached_local_dir: String::new(),
            probe_cached_course_dir: None,
            probe_cached_rev: 0,
            cached_is_git_repo: false,
            cached_has_index_json: false,
            cached_repo_matches_open_course: false,
            repo_files_rev: 0,
            file_tree_valid: false,
            file_tree_cached_rev: 0,
            file_tree_cached_len: 0,
            file_tree_cached_filter: String::new(),
            cached_file_tree: FileTreeNode::default(),
            dir_open_overrides: HashMap::new(),
            dir_toggle_rev: 0,
            flat_rows_cached_rev: (0, 0),
            flat_rows_valid: false,
            flat_file_rows: Vec::new(),
            memos_rev: 0,
            memo_cache_valid: false,
            memo_cache_rev: 0,
            memo_cache_len: 0,
            memo_cache_search: String::new(),
            cached_memo_roots: Vec::new(),
        }
    }
}

impl GitLibraryState {
    pub fn stop_lan(&mut self) {
        if let Some(mut h) = self.lan_handle.take() {
            h.stop();
        }
        self.lan_starting = false;
        self.lan_rx = None;
    }

    pub fn reset_for_course_switch(&mut self) {
        self.stop_lan();
        self.running = false;
        self.rx = None;
        self.ips_fetching = false;
        self.ips_rx = None;
        self.pending_confirm = None;
        self.feedback = None;
        self.viewing_file = None;
        self.file_viewer_rx = None;
        self.pull_conflict = false;
        self.status_short.clear();
        self.diff_stat.clear();
        self.commits.clear();
        self.repo_files.clear();
        self.memos.clear();
        self.new_branch_name.clear();
        self.file_filter.clear();
        self.dir_open_overrides.clear();
        self.probe_cache_valid = false;
        self.probe_rev = self.probe_rev.wrapping_add(1);
        self.file_tree_valid = false;
        self.flat_rows_valid = false;
        self.memo_cache_valid = false;
        self.memos_rev = self.memos_rev.wrapping_add(1);
        self.repo_files_rev = self.repo_files_rev.wrapping_add(1);
    }

    fn exec_cfg(&self, settings: &AppSettings) -> GitExecConfig {
        let one_shot_token = {
            let t = self.https_token_input.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        GitExecConfig {
            git_bin: if settings.git_bin.trim().is_empty() {
                "git".to_string()
            } else {
                settings.git_bin.trim().to_string()
            },
            ssh_key_path: settings.git_ssh_key_path.trim().to_string(),
            timeout_secs: settings.git_timeout_secs.clamp(15, 600),
            https_token: one_shot_token,
        }
    }

    pub fn connect_remote_async(&mut self, url: String, target_dir: String, settings: &AppSettings) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let dir = if target_dir.trim().is_empty() {
            derive_clone_target(&settings.git_clone_root, &url)
        } else {
            target_dir.trim().to_string()
        };
        self.remote_url = url.clone();
        self.local_dir = dir.clone();
        let cfg = self.exec_cfg(settings);
        self.spawn_job(move || match GitRepo::clone_from_with_config(&url, &dir, cfg) {
            Ok(repo) => GitJobDone::Command {
                ok: true,
                message: format!("同步/克隆成功：{}", redact_url_secrets(&url)),
                refresh_repo: true,
                open_dir: Some(repo.dir),
                pull_conflict: false,
                mutated_worktree: true,
                synced_remote: true,
            },
            Err(e) => GitJobDone::Command {
                ok: false,
                message: e.to_string(),
                refresh_repo: false,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: false,
                synced_remote: false,
            },
        });
    }

    fn repo(&self, settings: &AppSettings) -> Option<GitRepo> {
        let trimmed = self.local_dir.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(GitRepo::with_config(trimmed, self.exec_cfg(settings)))
        }
    }

    fn ensure_path_probes(&mut self, store: &CourseStore) {
        let trimmed_local = self.local_dir.trim();
        let same_local = self.probe_cached_local_dir == trimmed_local;
        let same_course = self.probe_cached_course_dir.as_deref() == store.course_dir.as_deref();
        if self.probe_cache_valid && same_local && same_course && self.probe_cached_rev == self.probe_rev
        {
            return;
        }
        self.probe_cached_local_dir.clear();
        self.probe_cached_local_dir.push_str(trimmed_local);
        self.probe_cached_course_dir = store.course_dir.clone();
        self.probe_cached_rev = self.probe_rev;
        self.probe_cache_valid = true;

        if trimmed_local.is_empty() {
            self.cached_is_git_repo = false;
            self.cached_has_index_json = false;
            self.cached_repo_matches_open_course = false;
            return;
        }
        let local = PathBuf::from(trimmed_local);
        self.cached_is_git_repo = local.join(".git").exists();
        self.cached_has_index_json = local.join("index.json").is_file();
        self.cached_repo_matches_open_course = match &store.course_dir {
            Some(open_dir) => {
                let canon_open = open_dir.canonicalize().unwrap_or_else(|_| open_dir.clone());
                let canon_local = local.canonicalize().unwrap_or(local);
                canon_open == canon_local || canon_open.starts_with(&canon_local)
            }
            None => false,
        };
    }

    fn repo_matches_open_course(&mut self, store: &CourseStore) -> bool {
        self.ensure_path_probes(store);
        self.cached_repo_matches_open_course
    }

    fn spawn_job<F>(&mut self, f: F)
    where
        F: FnOnce() -> GitJobDone + Send + 'static,
    {
        if self.running {
            return;
        }
        self.running = true;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = self.repaint_ctx.clone();
        std::thread::spawn(move || {
            let res = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
                Ok(res) => res,
                Err(_) => GitJobDone::Command {
                    ok: false,
                    message: "Git 后台任务发生内部错误，已中止".to_string(),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: false,
                    synced_remote: false,
                },
            };
            let _ = tx.send(res);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn spawn_ips_refresh(&mut self) {
        if self.ips_fetching {
            return;
        }
        self.ips_fetching = true;
        let (tx, rx) = mpsc::channel();
        self.ips_rx = Some(rx);
        let ctx = self.repaint_ctx.clone();
        std::thread::spawn(move || {
            let ips = get_local_ips();
            let _ = tx.send(ips);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn spawn_file_view_load(&mut self, abs: PathBuf, rel: String) {
        let (tx, rx) = mpsc::channel();
        self.file_viewer_rx = Some(rx);
        let ctx = self.repaint_ctx.clone();
        std::thread::spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                Ok(if bytes.len() > 256 * 1024 {
                    format!(
                        "{}\n\n... (文件过大，已截断前 256 KB)",
                        String::from_utf8_lossy(&bytes[..256 * 1024])
                    )
                } else {
                    String::from_utf8_lossy(&bytes).into_owned()
                })
            }))
            .unwrap_or_else(|_| Err("文件预览后台任务发生内部错误".to_string()));
            let _ = tx.send((rel, res));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn poll_file_viewer(&mut self) {
        let mut received = None;
        let mut disconnected = false;
        if let Some(rx) = &self.file_viewer_rx {
            match rx.try_recv() {
                Ok(res) => received = Some(res),
                Err(mpsc::TryRecvError::Disconnected) => disconnected = true,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if disconnected {
            self.file_viewer_rx = None;
            self.feedback = Some((false, "文件预览后台任务意外中断".to_string()));
        }
        if let Some((rel, res)) = received {
            self.file_viewer_rx = None;
            match res {
                Ok(text) => self.viewing_file = Some((rel, text)),
                Err(e) => self.feedback = Some((false, format!("读取文件失败: {e}"))),
            }
        }
    }

    pub fn refresh_async(&mut self, settings: &AppSettings) {
        let Some(repo) = self.repo(settings) else {
            return;
        };
        if !repo.is_git_repo() {
            self.cached_is_git_repo = false;
            return;
        }
        self.spawn_job(move || {
            let (current_branch, ahead_behind, status_short) = match repo.status_summary() {
                Ok((branch, ab, files)) => {
                    let short = files
                        .iter()
                        .map(|f| f.to_short_line())
                        .collect::<Vec<_>>()
                        .join("\n");
                    (branch, ab, short)
                }
                Err(_) => (
                    repo.current_branch().unwrap_or_default(),
                    repo.ahead_behind(),
                    repo.status_short().unwrap_or_default(),
                ),
            };
            let snap = GitRepoSnapshot {
                current_branch,
                ahead_behind,
                branches: repo.list_branches().unwrap_or_default(),
                status_short,
                diff_stat: repo.diff_stat_head().unwrap_or_default(),
                commits: repo.recent_commits(25).unwrap_or_default(),
                repo_files: repo.list_files(),
                memos: load_memos(&repo.dir),
            };
            GitJobDone::Refreshed(snap)
        });
    }

    fn touch_remote_last_synced(&mut self) {
        let url = redact_url_secrets(self.remote_url.trim());
        let dir = self.local_dir.trim().to_string();
        let now = Local::now().format("%Y-%m-%d %H:%M").to_string();
        let mut updated = false;
        for r in &mut self.saved_remotes {
            if (!url.is_empty() && r.url == url) || (!dir.is_empty() && r.local_dir == dir) {
                r.last_synced_at = now.clone();
                updated = true;
            }
        }
        if updated {
            let _ = save_saved_remotes(&self.remotes_catalog_path, &self.saved_remotes);
        }
    }

    fn poll_job(&mut self, store: &mut CourseStore, settings: &AppSettings) -> GitLibraryAction {
        let mut action = GitLibraryAction::None;
        let mut should_refresh = false;
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(done) => {
                self.running = false;
                self.rx = None;
                match done {
                    GitJobDone::Command {
                        ok,
                        message,
                        refresh_repo,
                        open_dir,
                        pull_conflict,
                        mutated_worktree,
                        synced_remote,
                    } => {
                        self.pull_conflict = pull_conflict;
                        self.feedback = Some((ok, message));
                        if let Some(dir) = open_dir {
                            self.local_dir = dir.display().to_string();
                        }
                        self.probe_rev = self.probe_rev.wrapping_add(1);
                        if ok && synced_remote {
                            self.touch_remote_last_synced();
                        }
                        if ok && mutated_worktree && self.repo_matches_open_course(store) {
                            action = GitLibraryAction::ReloadOpenCourse;
                        }
                        should_refresh = refresh_repo;
                    }
                    GitJobDone::Refreshed(snap) => {
                        self.current_branch = snap.current_branch;
                        self.ahead_behind = snap.ahead_behind;
                        self.branches = snap.branches;
                        self.status_short = snap.status_short;
                        self.diff_stat = snap.diff_stat;
                        self.commits = snap.commits;
                        self.repo_files = snap.repo_files;
                        self.memos = snap.memos;
                        self.probe_rev = self.probe_rev.wrapping_add(1);
                        self.repo_files_rev = self.repo_files_rev.wrapping_add(1);
                        self.file_tree_valid = false;
                        self.flat_rows_valid = false;
                        self.memos_rev = self.memos_rev.wrapping_add(1);
                        self.memo_cache_valid = false;
                    }
                    GitJobDone::ResourcesSynced {
                        ok,
                        message,
                        synced_tables,
                    } => {
                        if ok {
                            if let Some((vocab, exprs, grammar)) = synced_tables {
                                store.push_undo();
                                let (va, ea, ga) = merge_resources_only_into_bundle(
                                    &mut store.bundle,
                                    vocab,
                                    exprs,
                                    grammar,
                                );
                                self.feedback = Some((
                                    true,
                                    format!("{message}（合并至当前课程：词+{va} 表达+{ea} 语法+{ga}）"),
                                ));
                            } else {
                                self.feedback = Some((true, message));
                            }
                            should_refresh = true;
                        } else {
                            self.feedback = Some((false, message));
                        }
                    }
                    GitJobDone::AssetsTargetExists {
                        target,
                        file_count,
                        lang,
                    } => {
                        self.pending_confirm = Some(PendingConfirm::OverwriteAssets {
                            target,
                            file_count,
                            lang,
                        });
                    }
                }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.running = false;
                    self.rx = None;
                    self.feedback = Some((false, "Git 后台任务异常中断".to_string()));
                }
            }
        }
        if should_refresh {
            self.refresh_async(settings);
        }
        if let Some(rx) = &self.lan_rx {
            match rx.try_recv() {
                Ok(LanJobDone::Started { handle, ips }) => {
                    self.lan_starting = false;
                    self.lan_rx = None;
                    self.cached_local_ips = ips;
                    self.feedback = Some((
                        true,
                        format!("LAN 服务已启动：http://{}", handle.bound_addr),
                    ));
                    self.lan_handle = Some(handle);
                }
                Ok(LanJobDone::Failed(e)) => {
                    self.lan_starting = false;
                    self.lan_rx = None;
                    self.feedback = Some((false, e));
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.lan_starting = false;
                    self.lan_rx = None;
                    self.feedback = Some((false, "LAN 服务启动任务异常中断".to_string()));
                }
            }
        }
        if let Some(rx) = &self.ips_rx {
            match rx.try_recv() {
                Ok(ips) => {
                    self.ips_fetching = false;
                    self.ips_rx = None;
                    self.cached_local_ips = ips;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ips_fetching = false;
                    self.ips_rx = None;
                }
            }
        }
        action
    }
}

pub fn show_git_library_view(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut GitLibraryState,
    settings: &AppSettings,
    rt: &Runtime,
) -> GitLibraryAction {
    state.repaint_ctx = Some(ui.ctx().clone());
    if state.lan_handle.is_none() {
        let port = settings.git_default_lan_port;
        let git_bin = settings.git_bin.trim();
        let bind_addr = settings.git_lan_bind_address.trim();
        let token = settings.git_lan_token.trim();
        let sig_changed = match &state.last_lan_settings_sig {
            Some((p, b, a, t)) => {
                *p != port || b.as_str() != git_bin || a.as_str() != bind_addr || t.as_str() != token
            }
            None => true,
        };
        if sig_changed {
            if port >= 1024 {
                state.lan_cfg.port = port;
            }
            if !git_bin.is_empty() {
                state.lan_cfg.git_bin = git_bin.to_string();
            }
            if !bind_addr.is_empty() {
                state.lan_cfg.bind_addr = bind_addr.to_string();
            }
            if !token.is_empty() {
                state.lan_cfg.access_token = token.to_string();
            }
            state.last_lan_settings_sig = Some((
                port,
                git_bin.to_string(),
                bind_addr.to_string(),
                token.to_string(),
            ));
        }
    }

    let mut action = state.poll_job(store, settings);
    state.poll_file_viewer();
    state.ensure_path_probes(store);
    if state.running || state.lan_starting || state.ips_fetching {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
    if state.lan_handle.is_some() {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    if !state.remotes_loaded {
        state.saved_remotes = load_saved_remotes(&state.remotes_catalog_path);
        state.remotes_loaded = true;
    }

    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut state.sub_tab, GitSubTab::Sync, "🔄 同步与资源池");
        ui.selectable_value(
            &mut state.sub_tab,
            GitSubTab::Remotes,
            format!("⭐ 远程目录 ({})", state.saved_remotes.len()),
        );
        ui.selectable_value(&mut state.sub_tab, GitSubTab::Branches, "🌿 分支与历史");
        ui.selectable_value(
            &mut state.sub_tab,
            GitSubTab::Files,
            format!("📁 仓库文件 ({})", state.repo_files.len()),
        );
        ui.selectable_value(&mut state.sub_tab, GitSubTab::LanShare, "📡 LAN HTTP 共享");
        ui.selectable_value(
            &mut state.sub_tab,
            GitSubTab::Memo,
            format!("💬 留言板 ({})", state.memos.len()),
        );
        if state.running {
            ui.spinner();
            ui.colored_label(BRAND_TEAL, "后台 Git 任务运行中...");
        }
    });
    if let Some((ok, msg)) = &state.feedback {
        ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
    }
    ui.separator();

    let tab_action = match state.sub_tab {
        GitSubTab::Sync => show_sync_tab(ui, store, state, settings),
        GitSubTab::Remotes => {
            show_remotes_tab(ui, store, state, settings);
            GitLibraryAction::None
        }
        GitSubTab::Branches => {
            show_branches_tab(ui, state, settings);
            GitLibraryAction::None
        }
        GitSubTab::Files => show_files_tab(ui, state, settings),
        GitSubTab::LanShare => {
            show_lan_share_tab(ui, state, settings, rt);
            GitLibraryAction::None
        }
        GitSubTab::Memo => {
            show_memo_tab(ui, state, settings);
            GitLibraryAction::None
        }
    };
    if tab_action != GitLibraryAction::None {
        action = tab_action;
    }

    show_confirm_modal(ui.ctx(), store, state, settings);
    action
}

fn derive_clone_target(clone_root: &str, url: &str) -> String {
    let base = if clone_root.trim().is_empty() {
        directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().join("git_clones"))
            .unwrap_or_else(|| PathBuf::from(".turna_git"))
    } else {
        PathBuf::from(clone_root.trim())
    };
    let tail = url
        .trim()
        .trim_end_matches(&['/', '\\'][..])
        .rsplit(&['/', '\\', ':'][..])
        .next()
        .unwrap_or("course-repo")
        .trim_end_matches(".git");
    let sanitized: String = tail
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                || c.is_control()
            {
                '-'
            } else {
                c
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches(|c: char| c == ' ' || c == '.');
    let clean = if trimmed.is_empty() {
        "course-repo"
    } else {
        trimmed
    };
    base.join(clean).display().to_string()
}

fn show_sync_tab(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut GitLibraryState,
    settings: &AppSettings,
) -> GitLibraryAction {
    let mut action = GitLibraryAction::None;

    ui.horizontal_wrapped(|ui| {
        ui.label("本地 Git 仓库:");
        ui.add(
            TextEdit::singleline(&mut state.local_dir)
                .hint_text("选择已有 Git 克隆目录或目标目录...")
                .desired_width(320.0),
        );
        if ui.button("📂 浏览").clicked() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.local_dir = dir.display().to_string();
                state.refresh_async(settings);
            }
        }
        if ui
            .add_enabled(!state.running, egui::Button::new("🔄 刷新"))
            .clicked()
        {
            state.refresh_async(settings);
        }
        if state.cached_has_index_json
            && ui.button("📖 在编辑器打开此库").clicked()
        {
            action = GitLibraryAction::RequestOpenCourse(PathBuf::from(state.local_dir.trim()));
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.label("远程 URL:");
        ui.add(
            TextEdit::singleline(&mut state.remote_url)
                .hint_text("https://... 或 http://<lan-ip>:8765/...")
                .desired_width(320.0),
        );
        if ui
            .add_enabled(!state.running, egui::Button::new("⬇ 克隆/拉取到此目录"))
            .clicked()
        {
            let url = state.remote_url.clone();
            let dir = state.local_dir.clone();
            state.connect_remote_async(url, dir, settings);
        }
    });

    // OS Keyring HTTPS Token row
    ui.horizontal_wrapped(|ui| {
        ui.label("HTTPS 访问令牌 (OS Keyring):");
        ui.add(
            TextEdit::singleline(&mut state.https_token_input)
                .password(true)
                .hint_text("仅写入系统凭据库，不落盘明文...")
                .desired_width(220.0),
        );
        if ui.small_button("🔑 保存到系统凭据库").clicked() {
            let target_url = if !state.remote_url.trim().is_empty() {
                state.remote_url.trim().to_string()
            } else {
                state
                    .repo(settings)
                    .and_then(|r| r.remote_origin_url())
                    .unwrap_or_default()
            };
            match store_https_token(&target_url, &state.https_token_input) {
                Ok(()) => {
                    state.https_token_input.clear();
                    state.feedback = Some((true, "已将 HTTPS 令牌安全存入系统凭据库 (OS Keyring)".to_string()));
                }
                Err(e) => state.feedback = Some((false, e)),
            }
        }
        if ui.small_button("🗑 清除令牌").clicked() {
            let target_url = if !state.remote_url.trim().is_empty() {
                state.remote_url.trim().to_string()
            } else {
                state
                    .repo(settings)
                    .and_then(|r| r.remote_origin_url())
                    .unwrap_or_default()
            };
            match delete_https_token(&target_url) {
                Ok(()) => {
                    state.https_token_input.clear();
                    state.feedback = Some((true, "已清除该远程域名的系统凭据".to_string()));
                }
                Err(e) => state.feedback = Some((false, e)),
            }
        }
    });

    let Some(repo) = state.repo(settings) else {
        ui.weak("请先选择本地 Git 仓库目录。");
        return action;
    };
    if !state.cached_is_git_repo {
        ui.colored_label(WARN_AMBER, "当前目录尚未初始化为 Git 仓库（缺少 .git）。");
        return action;
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let (ahead, behind) = state.ahead_behind;
        ui.colored_label(
            BRAND_TEAL,
            RichText::new(format!(
                "当前分支: {}  (↑{ahead} ↓{behind})",
                state.current_branch
            ))
            .strong(),
        );
        if ui
            .add_enabled(!state.running, egui::Button::new("🔍 检查更新 (fetch)"))
            .clicked()
        {
            let r = repo.clone();
            state.spawn_job(move || match r.fetch() {
                Ok(out) => GitJobDone::Command {
                    ok: true,
                    message: if out.is_empty() {
                        "fetch 完成".to_string()
                    } else {
                        out
                    },
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: false,
                    synced_remote: false,
                },
                Err(e) => GitJobDone::Command {
                    ok: false,
                    message: e.to_string(),
                    refresh_repo: false,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: false,
                    synced_remote: false,
                },
            });
        }
        if ui
            .add_enabled(!state.running, egui::Button::new("⬇ 拉取 (pull --ff-only)"))
            .clicked()
        {
            let r = repo.clone();
            state.spawn_job(move || match r.pull_ff_only() {
                Ok(out) => GitJobDone::Command {
                    ok: true,
                    message: if out.is_empty() {
                        "已是最新".to_string()
                    } else {
                        out
                    },
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: true,
                    synced_remote: true,
                },
                Err(e) => GitJobDone::Command {
                    ok: false,
                    message: format!("快进拉取冲突，请选择冲突处理策略：{e}"),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: true,
                    mutated_worktree: false,
                    synced_remote: false,
                },
            });
        }
        if ui
            .add_enabled(
                !state.running,
                egui::Button::new("🔁 三表双向同步 (vocab/expr/grammar)"),
            )
            .clicked()
        {
            let r = repo.clone();
            let lang = store.bundle.index.language.clone();
            let local_vocab = store.bundle.vocab.clone();
            let local_exprs = store.bundle.expressions.clone();
            let local_grammar = store.bundle.grammar_points.clone();
            let v_ver = store.bundle.vocab_version;
            let e_ver = store.bundle.expressions_version;
            let g_ver = store.bundle.grammar_version.unwrap_or(1);
            state.spawn_job(move || {
                match r.sync_resources_tables(
                    &local_vocab,
                    &local_exprs,
                    &local_grammar,
                    &lang,
                    v_ver,
                    e_ver,
                    g_ver,
                ) {
                    Ok((vocab, exprs, grammar, msg)) => GitJobDone::ResourcesSynced {
                        ok: true,
                        message: msg,
                        synced_tables: Some((vocab, exprs, grammar)),
                    },
                    Err(e) => GitJobDone::ResourcesSynced {
                        ok: false,
                        message: e.to_string(),
                        synced_tables: None,
                    },
                }
            });
        }
        ui.label("目标语种:");
        if state.assets_lang_override.is_empty() {
            state.assets_lang_override = if !store.bundle.index.language.trim().is_empty() {
                store.bundle.index.language.clone()
            } else if !settings.git_default_lang_code.trim().is_empty() {
                settings.git_default_lang_code.clone()
            } else {
                "tr".to_string()
            };
        }
        ui.add(TextEdit::singleline(&mut state.assets_lang_override).desired_width(48.0));
        if ui
            .add_enabled(!state.running, egui::Button::new("📦 复制到 assets/courses"))
            .clicked()
        {
            let r = repo.clone();
            let custom_root = {
                let s = settings.git_assets_repo_root.trim();
                if !s.is_empty() {
                    Some(PathBuf::from(s))
                } else {
                    store.course_dir.as_ref().and_then(|d| {
                        d.ancestors()
                            .find(|a| a.join("assets/courses").is_dir())
                            .map(Path::to_path_buf)
                    })
                }
            };
            let lang = state.assets_lang_override.trim().to_string();
            state.spawn_job(move || {
                match copy_to_assets_checked(&r.dir, custom_root.as_deref(), &lang, false) {
                    Ok(target) => GitJobDone::Command {
                        ok: true,
                        message: format!("已复制完整课程树至 {}", target.display()),
                        refresh_repo: false,
                        open_dir: None,
                        pull_conflict: false,
                        mutated_worktree: false,
                        synced_remote: false,
                    },
                    Err(GitError::TargetExists { target, file_count }) => {
                        GitJobDone::AssetsTargetExists {
                            target,
                            file_count,
                            lang,
                        }
                    }
                    Err(e) => GitJobDone::Command {
                        ok: false,
                        message: e.to_string(),
                        refresh_repo: false,
                        open_dir: None,
                        pull_conflict: false,
                        mutated_worktree: false,
                        synced_remote: false,
                    },
                }
            });
        }
    });

    let p_git = crate::theme::palette(ui.ctx());
    if state.pull_conflict {
        crate::ui_kit::accent_card(ui, p_git.warn, |ui| {
            ui.colored_label(p_git.warn, "拉取存在分叉或本地冲突，请选择处理方案：");
            ui.horizontal_wrapped(|ui| {
                for (label, strat) in [
                    ("Rebase 变基拉取", ConflictStrategy::Rebase),
                    ("Stash + Pull + Pop", ConflictStrategy::StashPullPop),
                    ("放弃本次合并", ConflictStrategy::Abort),
                ] {
                    if ui
                        .add_enabled(!state.running, egui::Button::new(label))
                        .clicked()
                    {
                        let r = repo.clone();
                        state.spawn_job(move || match r.resolve_pull_conflict(strat) {
                            Ok(msg) => GitJobDone::Command {
                                ok: true,
                                message: msg,
                                refresh_repo: true,
                                open_dir: None,
                                pull_conflict: false,
                                mutated_worktree: strat != ConflictStrategy::Abort,
                                synced_remote: strat != ConflictStrategy::Abort,
                            },
                            Err(e) => GitJobDone::Command {
                                ok: false,
                                message: e.to_string(),
                                refresh_repo: true,
                                open_dir: None,
                                pull_conflict: true,
                                mutated_worktree: false,
                                synced_remote: false,
                            },
                        });
                    }
                }
            });
        });
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("提交说明:");
        let cw = crate::ui_kit::clamped_field_width(ui, 340.0, 128.0);
        ui.add(TextEdit::singleline(&mut state.commit_message).desired_width(cw));
        if ui
            .add_enabled(!state.running, egui::Button::new("确认并推送..."))
            .clicked()
        {
            state.pending_confirm = Some(PendingConfirm::PushConfirm {
                message: state.commit_message.clone(),
            });
        }
    });

    ui.separator();
    ui.label(RichText::new("变更预览 (git status -s / diff --stat):").strong());
    ScrollArea::vertical()
        .id_salt("git_status_scroll")
        .max_height(180.0)
        .show(ui, |ui| {
            let text = if state.status_short.is_empty() {
                "工作区干净".to_string()
            } else {
                format!("{}\n\n{}", state.status_short, state.diff_stat)
            };
            ui.monospace(text);
        });

    action
}

fn show_remotes_tab(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut GitLibraryState,
    settings: &AppSettings,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("名称:");
        ui.add(TextEdit::singleline(&mut state.remote_name).desired_width(120.0));
        ui.label("URL:");
        ui.add(TextEdit::singleline(&mut state.remote_url).desired_width(240.0));
        if ui.button("⭐ 保存/更新远程配置").clicked() {
            let url = state.remote_url.trim().to_string();
            let stored_url = redact_url_secrets(&url);
            let name = if state.remote_name.trim().is_empty() {
                format!("remote-{}", state.saved_remotes.len() + 1)
            } else {
                state.remote_name.trim().to_string()
            };
            let local_dir = if state.local_dir.trim().is_empty() && !url.is_empty() {
                derive_clone_target(&settings.git_clone_root, &url)
            } else {
                state.local_dir.trim().to_string()
            };
            let entry = SavedRemote {
                name: name.clone(),
                url: stored_url.clone(),
                local_dir,
                language: store.bundle.index.language.clone(),
                last_synced_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
            };
            if let Some(existing) = state
                .saved_remotes
                .iter_mut()
                .find(|r| r.name == name || (!stored_url.is_empty() && r.url == stored_url))
            {
                *existing = entry;
            } else {
                state.saved_remotes.push(entry);
            }
            let _ = save_saved_remotes(&state.remotes_catalog_path, &state.saved_remotes);
            state.remote_name.clear();
            state.feedback = Some((true, format!("已保存远程目录 `{name}`")));
        }
    });
    ui.weak("提示：双击任意远程行可快速连接并回填至同步页。");
    ui.separator();

    let mut rm_idx = None;
    let mut use_idx = None;
    let mut edit_idx = None;
    ScrollArea::vertical()
        .id_salt("git_saved_remotes_scroll")
        .show(ui, |ui| {
            if state.saved_remotes.is_empty() {
                ui.weak("尚无已保存远程目录，在上方输入名称和 URL 后保存即可快速切换。");
            }
            for (idx, r) in state.saved_remotes.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    let row_resp = ui.selectable_label(false, RichText::new(&r.name).strong());
                    if row_resp.double_clicked() {
                        use_idx = Some(idx);
                    }
                    ui.monospace(redact_url_secrets(&r.url));
                    ui.weak(&r.local_dir);
                    ui.weak(&r.last_synced_at);
                    if ui.small_button("连接").clicked() {
                        use_idx = Some(idx);
                    }
                    if ui.small_button("编辑").clicked() {
                        edit_idx = Some(idx);
                    }
                    if ui.small_button("删除").clicked() {
                        rm_idx = Some(idx);
                    }
                });
            }
        });

    if let Some(i) = use_idx {
        let r = state.saved_remotes[i].clone();
        state.sub_tab = GitSubTab::Sync;
        if !r.url.trim().is_empty() {
            state.connect_remote_async(r.url, r.local_dir, settings);
        } else {
            state.local_dir = r.local_dir;
            state.refresh_async(settings);
        }
    } else if let Some(i) = edit_idx {
        let r = state.saved_remotes[i].clone();
        state.remote_name = r.name;
        state.remote_url = r.url;
        state.local_dir = r.local_dir;
    } else if let Some(i) = rm_idx {
        state.saved_remotes.remove(i);
        let _ = save_saved_remotes(&state.remotes_catalog_path, &state.saved_remotes);
    }
}

fn show_branches_tab(ui: &mut Ui, state: &mut GitLibraryState, settings: &AppSettings) {
    let Some(repo) = state.repo(settings) else {
        ui.weak("请先在「同步」标签选择本地 Git 仓库。");
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label("新分支名:");
        let bw = crate::ui_kit::clamped_width(ui, 200.0, 110.0);
        ui.add(TextEdit::singleline(&mut state.new_branch_name).desired_width(bw));
        if ui
            .add_enabled(!state.running, egui::Button::new("➕ 创建并切换"))
            .clicked()
            && !state.new_branch_name.trim().is_empty()
        {
            let name = state.new_branch_name.trim().to_string();
            let r = repo.clone();
            state.new_branch_name.clear();
            state.spawn_job(move || match r.create_branch(&name) {
                Ok(_) => GitJobDone::Command {
                    ok: true,
                    message: format!("已切换至新分支 {name}"),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: true,
                    synced_remote: false,
                },
                Err(e) => GitJobDone::Command {
                    ok: false,
                    message: e.to_string(),
                    refresh_repo: false,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: false,
                    synced_remote: false,
                },
            });
        }
    });
    ui.separator();

    ui.label(RichText::new("本地分支（支持切换与删除）:").strong());
    let mut checkout_branch: Option<String> = None;
    let mut delete_branch: Option<String> = None;
    let running = state.running;
    let cur_branch = state.current_branch.as_str();
    for b in &state.branches {
        ui.horizontal(|ui| {
            let is_cur = b.as_str() == cur_branch;
            ui.colored_label(
                if is_cur {
                    BRAND_TEAL
                } else {
                    ui.visuals().text_color()
                },
                if is_cur {
                    format!("● {b} (当前)")
                } else {
                    format!("  {b}")
                },
            );
            if !is_cur {
                if ui
                    .add_enabled(!running, egui::Button::new("🔀 切换"))
                    .clicked()
                {
                    checkout_branch = Some(b.clone());
                }
                if ui
                    .add_enabled(!running, egui::Button::new("🗑 删除"))
                    .clicked()
                {
                    delete_branch = Some(b.clone());
                }
            }
        });
    }

    if let Some(name) = checkout_branch {
        let r = repo.clone();
        state.spawn_job(move || match r.checkout_branch(&name) {
            Ok(_) => GitJobDone::Command {
                ok: true,
                message: format!("已切换至分支 {name}"),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: true,
                synced_remote: false,
            },
            Err(e) => GitJobDone::Command {
                ok: false,
                message: e.to_string(),
                refresh_repo: false,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: false,
                synced_remote: false,
            },
        });
    } else if let Some(name) = delete_branch {
        state.pending_confirm = Some(PendingConfirm::DeleteBranch { name });
    }

    ui.separator();
    ui.label(RichText::new("最近提交历史（支持 Soft Reset / Hard Reset / Revert）:").strong());
    let mut soft_reset: Option<(String, String)> = None;
    let mut hard_reset: Option<(String, String)> = None;
    let mut revert_hash: Option<String> = None;
    let running = state.running;
    ScrollArea::vertical()
        .id_salt("git_commits_scroll")
        .max_height(240.0)
        .show(ui, |ui| {
            for c in &state.commits {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(&c.hash);
                    ui.weak(&c.date);
                    ui.strong(&c.author);
                    ui.label(&c.subject);
                    if ui
                        .add_enabled(!running, egui::Button::new("Soft Reset").small())
                        .on_hover_text("软回退到此次提交（保留工作区改动，需确认）")
                        .clicked()
                    {
                        soft_reset = Some((c.hash.clone(), c.subject.clone()));
                    }
                    if ui
                        .add_enabled(!running, egui::Button::new("Hard Reset").small())
                        .on_hover_text("强制回退并丢弃工作区改动（需二次确认）")
                        .clicked()
                    {
                        hard_reset = Some((c.hash.clone(), c.subject.clone()));
                    }
                    if ui
                        .add_enabled(!running, egui::Button::new("Revert").small())
                        .on_hover_text("生成反向提交撤销此次更改")
                        .clicked()
                    {
                        revert_hash = Some(c.hash.clone());
                    }
                });
            }
        });
    if let Some((hash, subject)) = soft_reset {
        state.pending_confirm = Some(PendingConfirm::SoftReset { hash, subject });
    } else if let Some((hash, subject)) = hard_reset {
        state.pending_confirm = Some(PendingConfirm::HardReset { hash, subject });
    } else if let Some(h) = revert_hash {
        let r = repo.clone();
        state.spawn_job(move || match r.revert_commit(&h) {
            Ok(_) => GitJobDone::Command {
                ok: true,
                message: format!("已 revert 提交 {h}"),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: true,
                synced_remote: false,
            },
            Err(e) => GitJobDone::Command {
                ok: false,
                message: e.to_string(),
                refresh_repo: false,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: false,
                synced_remote: false,
            },
        });
    }
}

#[derive(Default)]
struct FileTreeNode {
    dirs: BTreeMap<String, FileTreeNode>,
    files: Vec<(String, String)>, // (file_name, full_rel_path)
}

impl FileTreeNode {
    fn insert(&mut self, rel: &str) {
        let mut node = self;
        let parts: Vec<&str> = rel.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            if i + 1 == parts.len() {
                node.files.push(((*part).to_string(), rel.to_string()));
            } else {
                node = node.dirs.entry((*part).to_string()).or_default();
            }
        }
    }

    fn flatten_into(
        &self,
        depth: usize,
        prefix_id: &str,
        force_open: bool,
        overrides: &HashMap<String, bool>,
        out: &mut Vec<FlatFileRow>,
    ) {
        for (dir_name, child) in &self.dirs {
            let id = format!("{prefix_id}/{dir_name}");
            let open = if force_open {
                true
            } else {
                overrides.get(&id).copied().unwrap_or(depth == 0)
            };
            let child_count = child.dirs.len() + child.files.len();
            out.push(FlatFileRow::Dir {
                depth,
                id: id.clone(),
                name: dir_name.clone(),
                open,
                child_count,
            });
            if open {
                child.flatten_into(depth + 1, &id, force_open, overrides, out);
            }
        }
        for (fname, full_rel) in &self.files {
            out.push(FlatFileRow::File {
                depth,
                name: fname.clone(),
                full_rel: full_rel.clone(),
                is_index_json: fname == "index.json",
            });
        }
    }
}

impl GitLibraryState {
    fn ensure_file_tree_rows(&mut self) {
        let need_tree = !self.file_tree_valid
            || self.file_tree_cached_rev != self.repo_files_rev
            || self.file_tree_cached_len != self.repo_files.len()
            || self.file_tree_cached_filter != self.file_filter;
        if need_tree {
            let q = self.file_filter.trim().to_lowercase();
            let mut tree = FileTreeNode::default();
            for rel in &self.repo_files {
                if q.is_empty() || rel.to_lowercase().contains(&q) {
                    tree.insert(rel);
                }
            }
            self.cached_file_tree = tree;
            self.file_tree_cached_rev = self.repo_files_rev;
            self.file_tree_cached_len = self.repo_files.len();
            self.file_tree_cached_filter.clear();
            self.file_tree_cached_filter.push_str(&self.file_filter);
            self.file_tree_valid = true;
            self.flat_rows_valid = false;
        }
        let flat_key = (self.repo_files_rev, self.dir_toggle_rev);
        if !self.flat_rows_valid || self.flat_rows_cached_rev != flat_key {
            self.flat_file_rows.clear();
            let force_open = !self.file_filter.trim().is_empty();
            self.cached_file_tree.flatten_into(
                0,
                "",
                force_open,
                &self.dir_open_overrides,
                &mut self.flat_file_rows,
            );
            self.flat_rows_cached_rev = flat_key;
            self.flat_rows_valid = true;
        }
    }
}

fn show_files_tab(
    ui: &mut Ui,
    state: &mut GitLibraryState,
    settings: &AppSettings,
) -> GitLibraryAction {
    let mut action = GitLibraryAction::None;
    ui.horizontal(|ui| {
        ui.label("🔍 过滤仓库文件:");
        ui.add(TextEdit::singleline(&mut state.file_filter).desired_width(240.0));
        if ui
            .add_enabled(!state.running, egui::Button::new("🔄 刷新文件树"))
            .clicked()
        {
            state.refresh_async(settings);
        }
        ui.weak("（双击任意文本/JSON 文件可只读预览）");
    });
    ui.separator();

    state.ensure_file_tree_rows();
    let local_root = PathBuf::from(state.local_dir.trim());
    let mut open_request: Option<(PathBuf, String)> = None;
    let mut toggle_dir: Option<(String, bool)> = None;
    let row_height = 22.0_f32;
    let total_rows = state.flat_file_rows.len();
    ScrollArea::vertical()
        .id_salt("git_files_browser_scroll")
        .show_rows(ui, row_height, total_rows, |ui, row_range| {
            for row_idx in row_range {
                let Some(row) = state.flat_file_rows.get(row_idx) else {
                    continue;
                };
                ui.push_id(row_idx, |ui| {
                    ui.horizontal(|ui| {
                        match row {
                            FlatFileRow::Dir {
                                depth,
                                id,
                                name,
                                open,
                                child_count,
                            } => {
                                if *depth > 0 {
                                    ui.add_space((*depth as f32) * 16.0);
                                }
                                let arrow = if *open { "▾" } else { "▸" };
                                if ui
                                    .selectable_label(
                                        false,
                                        RichText::new(format!("{arrow} 📁 {name} ({child_count})")),
                                    )
                                    .clicked()
                                {
                                    toggle_dir = Some((id.clone(), !*open));
                                }
                            }
                            FlatFileRow::File {
                                depth,
                                name,
                                full_rel,
                                is_index_json,
                            } => {
                                if *depth > 0 {
                                    ui.add_space((*depth as f32) * 16.0);
                                }
                                let lbl = ui.selectable_label(false, RichText::new(name).monospace());
                                if lbl.double_clicked() {
                                    let abs = local_root.join(full_rel);
                                    open_request = Some((abs, full_rel.clone()));
                                }
                                if *is_index_json {
                                    if let Some(dir) =
                                        local_root.join(full_rel).parent().map(PathBuf::from)
                                    {
                                        if ui.small_button("📖 打开此课程").clicked() {
                                            action = GitLibraryAction::RequestOpenCourse(dir);
                                        }
                                    }
                                }
                            }
                        }
                    });
                });
            }
        });
    if let Some((dir_id, new_open)) = toggle_dir {
        state.dir_open_overrides.insert(dir_id, new_open);
        state.dir_toggle_rev = state.dir_toggle_rev.wrapping_add(1);
        state.flat_rows_valid = false;
    }
    if let Some((abs, rel)) = open_request {
        state.spawn_file_view_load(abs, rel);
    }
    let mut close_viewer = false;
    if let Some((ref rel, ref content)) = state.viewing_file {
        let mut open = true;
        egui::Window::new(format!("📄 仓库文件预览: {rel}"))
            .open(&mut open)
            .default_size([640.0, 460.0])
            .resizable(true)
            .show(ui.ctx(), |ui| {
                ScrollArea::both().show(ui, |ui| {
                    ui.monospace(content.as_str());
                });
            });
        if !open {
            close_viewer = true;
        }
    }
    if close_viewer {
        state.viewing_file = None;
    }
    action
}

fn show_lan_share_tab(
    ui: &mut Ui,
    state: &mut GitLibraryState,
    settings: &AppSettings,
    rt: &Runtime,
) {
    egui::Grid::new("lan_share_grid")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("绑定地址:");
            ui.add(TextEdit::singleline(&mut state.lan_cfg.bind_addr).desired_width(180.0));
            ui.end_row();

            ui.label("起始端口:");
            ui.add(egui::DragValue::new(&mut state.lan_cfg.port).range(1024..=65535));
            ui.end_row();

            ui.label("访问令牌 (可选):");
            ui.add(
                TextEdit::singleline(&mut state.lan_cfg.access_token)
                    .password(true)
                    .desired_width(220.0),
            );
            ui.end_row();

            ui.label("IP 白名单 (逗号分隔，留空不限):");
            ui.add(
                TextEdit::singleline(&mut state.lan_allowed_ips_input)
                    .hint_text("如 192.168.1.10, 127.0.0.1")
                    .desired_width(260.0),
            );
            ui.end_row();

            ui.label("访问模式:");
            ui.checkbox(
                &mut state.lan_cfg.read_only,
                "只读共享（拦截 git-receive-pack）",
            );
            ui.end_row();
        });

    ui.horizontal(|ui| {
        if state.lan_handle.is_none() {
            if ui
                .add_enabled(
                    !state.lan_starting,
                    egui::Button::new(if state.lan_starting {
                        "⏳ 正在启动 LAN 服务..."
                    } else {
                        "🚀 启动 LAN Git Smart HTTP 服务"
                    }),
                )
                .clicked()
            {
                let mut cfg = state.lan_cfg.clone();
                cfg.repo_dir = PathBuf::from(state.local_dir.trim());
                cfg.git_bin = if settings.git_bin.trim().is_empty() {
                    "git".to_string()
                } else {
                    settings.git_bin.trim().to_string()
                };
                cfg.allowed_ips = state
                    .lan_allowed_ips_input
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                let (tx, rx) = mpsc::channel();
                state.lan_starting = true;
                state.lan_rx = Some(rx);
                let ctx = ui.ctx().clone();
                rt.spawn(async move {
                    let msg = match start_lan_share(cfg).await {
                        Ok(h) => {
                            let ips = tokio::task::spawn_blocking(get_local_ips)
                                .await
                                .unwrap_or_default();
                            LanJobDone::Started { handle: h, ips }
                        }
                        Err(e) => LanJobDone::Failed(e),
                    };
                    let _ = tx.send(msg);
                    ctx.request_repaint();
                });
            }
        } else {
            if ui.button("⏹ 停止 LAN 服务").clicked() {
                if let Some(mut h) = state.lan_handle.take() {
                    h.stop();
                }
                state.feedback = Some((true, "LAN 服务已停止".to_string()));
            }
            if ui
                .add_enabled(!state.ips_fetching, egui::Button::new("🔄 刷新本机 IP").small())
                .clicked()
            {
                state.spawn_ips_refresh();
            }
        }
    });

    if state.lan_handle.is_some() && state.cached_local_ips.is_empty() && !state.ips_fetching {
        state.spawn_ips_refresh();
    }
    if let Some(handle) = &state.lan_handle {
        ui.separator();
        let port = handle.bound_addr.port();
        ui.label(RichText::new("本机局域网共享地址:").strong().color(BRAND_TEAL));
        for ip in &state.cached_local_ips {
            let url = format!("http://{ip}:{port}/");
            ui.horizontal(|ui| {
                ui.monospace(&url);
                if ui.small_button("📋 复制 URL").clicked() {
                    ui.ctx().copy_text(url.clone());
                    state.feedback = Some((true, format!("已复制 {url}")));
                }
            });
        }
        let peers = handle.active_peers();
        ui.label(format!("在线客户端 ({}): {}", peers.len(), peers.join(", ")));
        ScrollArea::vertical()
            .id_salt("lan_logs_scroll")
            .max_height(150.0)
            .show(ui, |ui| {
                for l in handle.recent_logs() {
                    ui.monospace(l);
                }
            });
    }
}

impl GitLibraryState {
    fn ensure_memo_threads(&mut self) {
        if self.memo_cache_valid
            && self.memo_cache_rev == self.memos_rev
            && self.memo_cache_len == self.memos.len()
            && self.memo_cache_search == self.memo_search
        {
            return;
        }
        fn thread_matches(node: &MemoThreadNode, q: &str) -> bool {
            if q.is_empty() {
                return true;
            }
            node.entry.content.to_lowercase().contains(q)
                || node.entry.author.to_lowercase().contains(q)
                || node.replies.iter().any(|r| thread_matches(r, q))
        }
        let q = self.memo_search.trim().to_lowercase();
        let forest = build_memo_threads(&self.memos);
        self.cached_memo_roots = forest
            .into_iter()
            .filter(|root| thread_matches(root, &q))
            .collect();
        self.memo_cache_rev = self.memos_rev;
        self.memo_cache_len = self.memos.len();
        self.memo_cache_search.clear();
        self.memo_cache_search.push_str(&self.memo_search);
        self.memo_cache_valid = true;
    }
}

fn show_memo_tab(ui: &mut Ui, state: &mut GitLibraryState, settings: &AppSettings) {
    let Some(repo) = state.repo(settings) else {
        ui.weak("请先在「同步」标签选择本地 Git 仓库。");
        return;
    };

    // Locked system username (matches Python getpass.getuser() — cannot impersonate other authors)
    let locked_user = state.memo_author.clone();
    let p_memo = crate::theme::palette(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label("当前系统用户 (已锁定):");
        ui.colored_label(p_memo.accent_text, RichText::new(&locked_user).strong());
        ui.label("搜索:");
        let sw = crate::ui_kit::clamped_width(ui, 180.0, 100.0);
        ui.add(TextEdit::singleline(&mut state.memo_search).desired_width(sw));
        if ui
            .add_enabled(!state.running, egui::Button::new("刷新留言"))
            .clicked()
        {
            state.refresh_async(settings);
        }
    });

    if let Some(ref pid) = state.memo_reply_to.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(p_memo.accent_text, format!("正在回复留言 {pid}"));
            if ui.small_button("取消回复").clicked() {
                state.memo_reply_to = None;
            }
        });
    }

    ui.horizontal_wrapped(|ui| {
        let mw = crate::ui_kit::clamped_field_width(ui, 400.0, 108.0);
        let input_resp = ui.add(
            TextEdit::singleline(&mut state.memo_input)
                .hint_text("输入团队留言（回车发送；仅提交 .collaboration_memo.json 并同步远端）...")
                .desired_width(mw),
        );
        let enter_send = input_resp.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Enter))
            && !state.running;
        if (enter_send
            || ui
                .add_enabled(!state.running, egui::Button::new("发送并同步"))
                .clicked())
            && !state.memo_input.trim().is_empty()
        {
            let r = repo.clone();
            let author = locked_user.clone();
            let content = state.memo_input.clone();
            let parent = state.memo_reply_to.clone();
            state.memo_input.clear();
            state.memo_reply_to = None;
            state.spawn_job(move || match post_memo_and_sync(&r, &author, &content, parent) {
                Ok(_) => GitJobDone::Command {
                    ok: true,
                    message: "留言已发布并同步".to_string(),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: false,
                    synced_remote: true,
                },
                Err(e) => GitJobDone::Command {
                    ok: false,
                    message: format!("留言同步失败：{e}"),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                    mutated_worktree: false,
                    synced_remote: false,
                },
            });
        }
    });

    ui.separator();
    state.ensure_memo_threads();

    const PAGE_SIZE: usize = 20;
    let total_roots = state.cached_memo_roots.len();
    let total_pages = (total_roots + PAGE_SIZE - 1).max(1) / PAGE_SIZE;
    if state.memo_page >= total_pages {
        state.memo_page = total_pages.saturating_sub(1);
    }
    let start = state.memo_page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(total_roots);

    let mut save_edit: Option<(String, String)> = None;

    let roots = &state.cached_memo_roots[start..end];
    let memo_edit_id = &mut state.memo_edit_id;
    let memo_edit_draft = &mut state.memo_edit_draft;
    let memo_reply_to = &mut state.memo_reply_to;
    let pending_confirm = &mut state.pending_confirm;
    ScrollArea::vertical()
        .id_salt("git_memo_scroll")
        .max_height(260.0)
        .show(ui, |ui| {
            for root in roots {
                for (depth, entry) in root.flatten() {
                    render_memo_row(
                        ui,
                        entry,
                        depth,
                        &locked_user,
                        memo_edit_id,
                        memo_edit_draft,
                        memo_reply_to,
                        pending_confirm,
                        &mut save_edit,
                    );
                }
            }
        });

    if total_pages > 1 {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(state.memo_page > 0, egui::Button::new("⬅ 上一页"))
                .clicked()
            {
                state.memo_page -= 1;
            }
            ui.label(format!(
                "第 {} / {} 页（共 {} 个主帖）",
                state.memo_page + 1,
                total_pages,
                total_roots
            ));
            if ui
                .add_enabled(
                    state.memo_page + 1 < total_pages,
                    egui::Button::new("下一页 ➡"),
                )
                .clicked()
            {
                state.memo_page += 1;
            }
        });
    }

    if let Some((mid, content)) = save_edit {
        state.memo_edit_id = None;
        let r = repo.clone();
        let actor = locked_user;
        state.spawn_job(move || match edit_memo_and_sync(&r, &mid, &actor, &content) {
            Ok(true) => GitJobDone::Command {
                ok: true,
                message: "留言已更新并同步".to_string(),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: false,
                synced_remote: true,
            },
            Ok(false) => GitJobDone::Command {
                ok: false,
                message: "仅作者本人可编辑此留言".to_string(),
                refresh_repo: false,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: false,
                synced_remote: false,
            },
            Err(e) => GitJobDone::Command {
                ok: false,
                message: format!("更新留言同步失败：{e}"),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
                mutated_worktree: false,
                synced_remote: false,
            },
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_memo_row(
    ui: &mut Ui,
    m: &MemoEntry,
    depth: usize,
    locked_user: &str,
    memo_edit_id: &mut Option<String>,
    memo_edit_draft: &mut String,
    memo_reply_to: &mut Option<String>,
    pending_confirm: &mut Option<PendingConfirm>,
    save_edit: &mut Option<(String, String)>,
) {
    ui.horizontal_wrapped(|ui| {
        if depth > 0 {
            ui.add_space((depth.min(5) as f32) * 18.0);
            ui.weak("↳");
        }
        ui.strong(&m.author);
        ui.weak(&m.created_at);
        if !m.ip.is_empty() {
            ui.weak(format!("({})", m.ip));
        }
        if m.edited_at.is_some() {
            ui.weak("[已编辑]");
        }
        if memo_edit_id.as_deref() == Some(m.id.as_str()) {
            let ew = crate::ui_kit::clamped_width(ui, 240.0, 120.0);
            ui.add(TextEdit::singleline(memo_edit_draft).desired_width(ew));
            if ui.small_button("保存").clicked() {
                *save_edit = Some((m.id.clone(), memo_edit_draft.clone()));
            }
            if ui.small_button("取消").clicked() {
                *memo_edit_id = None;
            }
        } else {
            ui.label(&m.content);
            if ui.small_button("回复").clicked() {
                *memo_reply_to = Some(m.id.clone());
            }
            if m.author == locked_user {
                if ui.small_button("✏").clicked() {
                    *memo_edit_id = Some(m.id.clone());
                    *memo_edit_draft = m.content.clone();
                }
                if ui.small_button("🗑").clicked() {
                    let preview: String = m.content.chars().take(30).collect();
                    *pending_confirm = Some(PendingConfirm::DeleteMemo {
                        id: m.id.clone(),
                        preview,
                    });
                }
            }
        }
    });
}

fn show_confirm_modal(
    ctx: &egui::Context,
    store: &mut CourseStore,
    state: &mut GitLibraryState,
    settings: &AppSettings,
) {
    let Some(confirm) = state.pending_confirm.clone() else {
        return;
    };
    let mut close = false;
    crate::ui_kit::responsive_window("操作确认", ctx, [460.0, 260.0])
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| match &confirm {
            PendingConfirm::PushConfirm { message } => {
                ui.label(RichText::new("确认提交并推送当前仓库变更？").strong());
                ui.label(format!("提交说明：{message}"));
                if store.is_dirty() && state.repo_matches_open_course(store) {
                    ui.colored_label(
                        WARN_AMBER,
                        "检测到当前打开的课程有未保存改动，推送前将自动校验并保存课程。",
                    );
                }
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("push_confirm_diff")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        let summary = if state.status_short.is_empty() {
                            "（工作区无新改动，仅推送已有本地提交）".to_string()
                        } else {
                            format!("{}\n\n{}", state.status_short, state.diff_stat)
                        };
                        ui.monospace(summary);
                    });
                ui.horizontal(|ui| {
                    if ui.button("✅ 确认提交并推送").clicked() {
                        close = true;
                        let mut ok_to_push = true;
                        if store.is_dirty() && state.repo_matches_open_course(store) {
                            let res = store.save_with_validator(&NativeCourseValidator);
                            if !res.ok {
                                state.feedback = Some((
                                    false,
                                    format!("推送前自动保存课程失败，已取消推送：{}", res.message),
                                ));
                                ok_to_push = false;
                            }
                        }
                        if ok_to_push {
                            if let Some(r) = state.repo(settings) {
                                let msg = message.clone();
                                state.spawn_job(move || match r.commit_and_push(&msg) {
                                    Ok(out) => GitJobDone::Command {
                                        ok: true,
                                        message: if out.is_empty() {
                                            "推送成功".to_string()
                                        } else {
                                            out
                                        },
                                        refresh_repo: true,
                                        open_dir: None,
                                        pull_conflict: false,
                                        mutated_worktree: false,
                                        synced_remote: true,
                                    },
                                    Err(e) => GitJobDone::Command {
                                        ok: false,
                                        message: e.to_string(),
                                        refresh_repo: true,
                                        open_dir: None,
                                        pull_conflict: false,
                                        mutated_worktree: false,
                                        synced_remote: false,
                                    },
                                });
                            }
                        }
                    }
                    if ui.button("取消").clicked() {
                        close = true;
                    }
                });
            }
            PendingConfirm::SoftReset { hash, subject } => {
                ui.colored_label(
                    WARN_AMBER,
                    RichText::new(format!("确认软重置 (git reset --soft {hash})？")).strong(),
                );
                ui.label(format!("目标提交：{subject}"));
                ui.label("将移动分支指针至该提交，工作区与暂存区改动会被保留。");
                ui.horizontal(|ui| {
                    if ui.button("⏪ 确认软重置").clicked() {
                        close = true;
                        if let Some(r) = state.repo(settings) {
                            let h = hash.clone();
                            state.spawn_job(move || match r.reset_to(&h, false) {
                                Ok(_) => GitJobDone::Command {
                                    ok: true,
                                    message: format!("已 reset --soft 至 {h}"),
                                    refresh_repo: true,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                                Err(e) => GitJobDone::Command {
                                    ok: false,
                                    message: e.to_string(),
                                    refresh_repo: false,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                            });
                        }
                    }
                    if ui.button("取消").clicked() {
                        close = true;
                    }
                });
            }
            PendingConfirm::OverwriteAssets {
                target,
                file_count,
                lang,
            } => {
                ui.colored_label(
                    WARN_AMBER,
                    RichText::new(format!(
                        "目标目录已存在且非空（共 {file_count} 个文件）：{}",
                        target.display()
                    ))
                    .strong(),
                );
                ui.label("确认覆盖复制当前仓库内容至该目录？");
                ui.horizontal(|ui| {
                    if ui.button("✅ 确认覆盖复制").clicked() {
                        close = true;
                        if let Some(r) = state.repo(settings) {
                            let custom_root = {
                                let s = settings.git_assets_repo_root.trim();
                                if !s.is_empty() {
                                    Some(PathBuf::from(s))
                                } else {
                                    store.course_dir.as_ref().and_then(|d| {
                                        d.ancestors()
                                            .find(|a| a.join("assets/courses").is_dir())
                                            .map(Path::to_path_buf)
                                    })
                                }
                            };
                            let lang_c = lang.clone();
                            state.spawn_job(move || {
                                match copy_to_assets_checked(
                                    &r.dir,
                                    custom_root.as_deref(),
                                    &lang_c,
                                    true,
                                ) {
                                    Ok(dest) => GitJobDone::Command {
                                        ok: true,
                                        message: format!("已覆盖复制完整课程树至 {}", dest.display()),
                                        refresh_repo: false,
                                        open_dir: None,
                                        pull_conflict: false,
                                        mutated_worktree: false,
                                        synced_remote: false,
                                    },
                                    Err(e) => GitJobDone::Command {
                                        ok: false,
                                        message: e.to_string(),
                                        refresh_repo: false,
                                        open_dir: None,
                                        pull_conflict: false,
                                        mutated_worktree: false,
                                        synced_remote: false,
                                    },
                                }
                            });
                        }
                    }
                    if ui.button("取消").clicked() {
                        close = true;
                    }
                });
            }
            PendingConfirm::HardReset { hash, subject } => {
                ui.colored_label(
                    DANGER_RED,
                    RichText::new(format!("危险操作：强制重置 (git reset --hard {hash})")).strong(),
                );
                ui.label(format!("目标提交：{subject}"));
                ui.label("所有未提交的本地修改将被永久丢弃且无法撤销！");
                ui.horizontal(|ui| {
                    if ui.button("⚠ 确认强制重置").clicked() {
                        close = true;
                        if let Some(r) = state.repo(settings) {
                            let h = hash.clone();
                            state.spawn_job(move || match r.reset_to(&h, true) {
                                Ok(_) => GitJobDone::Command {
                                    ok: true,
                                    message: format!("已 reset --hard 至 {h}"),
                                    refresh_repo: true,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: true,
                                    synced_remote: false,
                                },
                                Err(e) => GitJobDone::Command {
                                    ok: false,
                                    message: e.to_string(),
                                    refresh_repo: false,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                            });
                        }
                    }
                    if ui.button("取消").clicked() {
                        close = true;
                    }
                });
            }
            PendingConfirm::DeleteBranch { name } => {
                ui.label(RichText::new(format!("确认删除本地分支 `{name}`？")).strong());
                ui.horizontal(|ui| {
                    if ui.button("🗑 确认删除").clicked() {
                        close = true;
                        if let Some(r) = state.repo(settings) {
                            let n = name.clone();
                            state.spawn_job(move || match r.delete_branch(&n) {
                                Ok(_) => GitJobDone::Command {
                                    ok: true,
                                    message: format!("已删除分支 {n}"),
                                    refresh_repo: true,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                                Err(e) => GitJobDone::Command {
                                    ok: false,
                                    message: e.to_string(),
                                    refresh_repo: false,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                            });
                        }
                    }
                    if ui.button("取消").clicked() {
                        close = true;
                    }
                });
            }
            PendingConfirm::DeleteMemo { id, preview } => {
                ui.label(RichText::new("确认删除此留言及其所有子回复？").strong());
                ui.weak(format!("「{preview}」"));
                ui.horizontal(|ui| {
                    if ui.button("🗑 确认删除并同步").clicked() {
                        close = true;
                        if let Some(r) = state.repo(settings) {
                            let mid = id.clone();
                            let actor = state.memo_author.clone();
                            state.spawn_job(move || match delete_memo_and_sync(&r, &mid, &actor) {
                                Ok(true) => GitJobDone::Command {
                                    ok: true,
                                    message: "留言已删除并同步远端".to_string(),
                                    refresh_repo: true,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: true,
                                },
                                Ok(false) => GitJobDone::Command {
                                    ok: false,
                                    message: "仅作者本人可删除此留言".to_string(),
                                    refresh_repo: false,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                                Err(e) => GitJobDone::Command {
                                    ok: false,
                                    message: format!("删除留言同步失败：{e}"),
                                    refresh_repo: true,
                                    open_dir: None,
                                    pull_conflict: false,
                                    mutated_worktree: false,
                                    synced_remote: false,
                                },
                            });
                        }
                    }
                    if ui.button("取消").clicked() {
                        close = true;
                    }
                });
            }
        });
    if close {
        state.pending_confirm = None;
    }
}

#[cfg(test)]
mod tests {
    use super::derive_clone_target;

    #[test]
    fn derive_clone_target_sanitizes_windows_illegal_chars_and_colons() {
        let p = derive_clone_target(r"C:\repos", "git@github.com:org/host:my?repo*.git/");
        assert!(
            p.ends_with("my-repo-"),
            "expected sanitized leaf dir ending in my-repo-, got: {p}"
        );
        let p2 = derive_clone_target(r"C:\repos", "https://example.com/turna-tr.git");
        assert!(
            p2.ends_with("turna-tr"),
            "expected sanitized leaf dir ending in turna-tr, got: {p2}"
        );
    }
}
