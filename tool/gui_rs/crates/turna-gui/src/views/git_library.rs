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

use std::collections::BTreeMap;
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

    // Async worker
    pub running: bool,
    rx: Option<mpsc::Receiver<GitJobDone>>,

    // LAN share
    pub lan_cfg: LanShareConfig,
    pub lan_allowed_ips_input: String,
    pub cached_local_ips: Vec<String>,
    pub lan_handle: Option<LanShareHandle>,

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
            running: false,
            rx: None,
            lan_cfg: LanShareConfig::default(),
            lan_allowed_ips_input: String::new(),
            cached_local_ips: Vec::new(),
            lan_handle: None,
            memo_author: current_system_username(),
            memo_input: String::new(),
            memo_reply_to: None,
            memo_edit_id: None,
            memo_edit_draft: String::new(),
            memo_search: String::new(),
            memo_page: 0,
            memos: Vec::new(),
            feedback: None,
        }
    }
}

impl GitLibraryState {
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

    fn repo_matches_open_course(&self, store: &CourseStore) -> bool {
        let Some(open_dir) = &store.course_dir else {
            return false;
        };
        let local = PathBuf::from(self.local_dir.trim());
        if local.as_os_str().is_empty() {
            return false;
        }
        let canon_open = open_dir.canonicalize().unwrap_or_else(|_| open_dir.clone());
        let canon_local = local.canonicalize().unwrap_or(local);
        canon_open == canon_local || canon_open.starts_with(&canon_local)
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
        std::thread::spawn(move || {
            let res = f();
            let _ = tx.send(res);
        });
    }

    pub fn refresh_async(&mut self, settings: &AppSettings) {
        let Some(repo) = self.repo(settings) else {
            return;
        };
        if !repo.is_git_repo() {
            return;
        }
        self.spawn_job(move || {
            let snap = GitRepoSnapshot {
                current_branch: repo.current_branch().unwrap_or_default(),
                ahead_behind: repo.ahead_behind(),
                branches: repo.list_branches().unwrap_or_default(),
                status_short: repo.status_short().unwrap_or_default(),
                diff_stat: repo.diff_stat_head().unwrap_or_default(),
                commits: repo.recent_commits(25).unwrap_or_default(),
                repo_files: repo.list_files(),
                memos: load_memos(&repo.dir),
            };
            GitJobDone::Refreshed(snap)
        });
    }

    fn touch_remote_last_synced(&mut self) {
        let url = self.remote_url.trim().to_string();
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
            if let Ok(done) = rx.try_recv() {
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
        }
        if should_refresh {
            self.refresh_async(settings);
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
    let cur_lan_sig = (
        settings.git_default_lan_port,
        settings.git_bin.trim().to_string(),
        settings.git_lan_bind_address.trim().to_string(),
        settings.git_lan_token.trim().to_string(),
    );
    if state.lan_handle.is_none() && state.last_lan_settings_sig.as_ref() != Some(&cur_lan_sig) {
        if cur_lan_sig.0 >= 1024 {
            state.lan_cfg.port = cur_lan_sig.0;
        }
        if !cur_lan_sig.1.is_empty() {
            state.lan_cfg.git_bin = cur_lan_sig.1.clone();
        }
        if !cur_lan_sig.2.is_empty() {
            state.lan_cfg.bind_addr = cur_lan_sig.2.clone();
        }
        if !cur_lan_sig.3.is_empty() {
            state.lan_cfg.access_token = cur_lan_sig.3.clone();
        }
        state.last_lan_settings_sig = Some(cur_lan_sig);
    }

    let mut action = state.poll_job(store, settings);
    if state.running {
        ui.ctx().request_repaint();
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
        if let Some(repo) = state.repo(settings) {
            if repo.dir.join("index.json").is_file()
                && ui.button("📖 在编辑器打开此库").clicked()
            {
                action = GitLibraryAction::RequestOpenCourse(repo.dir);
            }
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
    if !repo.is_git_repo() {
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

    if state.pull_conflict {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.colored_label(WARN_AMBER, "⚠ 拉取存在分叉或本地冲突，请选择处理方案：");
            ui.horizontal(|ui| {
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
    ui.horizontal(|ui| {
        ui.label("提交说明:");
        ui.add(TextEdit::singleline(&mut state.commit_message).desired_width(340.0));
        if ui
            .add_enabled(!state.running, egui::Button::new("⬆ 确认并推送..."))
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
                url: url.clone(),
                local_dir,
                language: store.bundle.index.language.clone(),
                last_synced_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
            };
            if let Some(existing) = state
                .saved_remotes
                .iter_mut()
                .find(|r| r.name == name || (!url.is_empty() && r.url == url))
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
                ui.horizontal(|ui| {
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
                    if ui.small_button("✏ 编辑").clicked() {
                        edit_idx = Some(idx);
                    }
                    if ui.small_button("🗑").clicked() {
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
    ui.horizontal(|ui| {
        ui.label("新分支名:");
        ui.add(TextEdit::singleline(&mut state.new_branch_name).desired_width(200.0));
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
    let branches = state.branches.clone();
    let cur_branch = state.current_branch.clone();
    for b in &branches {
        ui.horizontal(|ui| {
            let is_cur = b == &cur_branch;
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
                    .add_enabled(!state.running, egui::Button::new("🔀 切换"))
                    .clicked()
                {
                    let r = repo.clone();
                    let name = b.clone();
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
                }
                if ui
                    .add_enabled(!state.running, egui::Button::new("🗑 删除"))
                    .clicked()
                {
                    state.pending_confirm = Some(PendingConfirm::DeleteBranch { name: b.clone() });
                }
            }
        });
    }

    ui.separator();
    ui.label(RichText::new("最近提交历史（支持 Soft Reset / Hard Reset / Revert）:").strong());
    let commits = state.commits.clone();
    ScrollArea::vertical()
        .id_salt("git_commits_scroll")
        .max_height(240.0)
        .show(ui, |ui| {
            for c in &commits {
                ui.horizontal(|ui| {
                    ui.monospace(&c.hash);
                    ui.weak(&c.date);
                    ui.strong(&c.author);
                    ui.label(&c.subject);
                    if ui
                        .add_enabled(!state.running, egui::Button::new("⏪ Soft Reset"))
                        .on_hover_text("软回退到此次提交（保留工作区改动，需确认）")
                        .clicked()
                    {
                        state.pending_confirm = Some(PendingConfirm::SoftReset {
                            hash: c.hash.clone(),
                            subject: c.subject.clone(),
                        });
                    }
                    if ui
                        .add_enabled(!state.running, egui::Button::new("⚠ Hard Reset"))
                        .on_hover_text("强制回退并丢弃工作区改动（需二次确认）")
                        .clicked()
                    {
                        state.pending_confirm = Some(PendingConfirm::HardReset {
                            hash: c.hash.clone(),
                            subject: c.subject.clone(),
                        });
                    }
                    if ui
                        .add_enabled(!state.running, egui::Button::new("↩ Revert"))
                        .on_hover_text("生成反向提交撤销此次更改")
                        .clicked()
                    {
                        let r = repo.clone();
                        let h = c.hash.clone();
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
                });
            }
        });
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
}

fn render_file_tree(
    ui: &mut Ui,
    node: &FileTreeNode,
    local_root: &Path,
    prefix_id: &str,
    action: &mut GitLibraryAction,
    open_viewer: &mut Option<(String, String)>,
) {
    for (dir_name, child) in &node.dirs {
        let id = format!("{prefix_id}/{dir_name}");
        egui::CollapsingHeader::new(format!("📁 {dir_name}"))
            .id_salt(&id)
            .default_open(prefix_id.is_empty())
            .show(ui, |ui| {
                render_file_tree(ui, child, local_root, &id, action, open_viewer);
            });
    }
    for (fname, full_rel) in &node.files {
        ui.horizontal(|ui| {
            let lbl = ui.selectable_label(false, RichText::new(fname).monospace());
            if lbl.double_clicked() {
                let abs = local_root.join(full_rel);
                if let Ok(bytes) = std::fs::read(&abs) {
                    let text = if bytes.len() > 256 * 1024 {
                        format!(
                            "{}\n\n... (文件过大，已截断前 256 KB)",
                            String::from_utf8_lossy(&bytes[..256 * 1024])
                        )
                    } else {
                        String::from_utf8_lossy(&bytes).into_owned()
                    };
                    *open_viewer = Some((full_rel.clone(), text));
                }
            }
            if fname == "index.json" {
                if let Some(dir) = local_root.join(full_rel).parent().map(PathBuf::from) {
                    if ui.small_button("📖 打开此课程").clicked() {
                        *action = GitLibraryAction::RequestOpenCourse(dir);
                    }
                }
            }
        });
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

    let q = state.file_filter.trim().to_lowercase();
    let mut tree = FileTreeNode::default();
    for rel in &state.repo_files {
        if q.is_empty() || rel.to_lowercase().contains(&q) {
            tree.insert(rel);
        }
    }
    let local_root = PathBuf::from(state.local_dir.trim());
    let mut open_viewer: Option<(String, String)> = None;
    ScrollArea::vertical()
        .id_salt("git_files_browser_scroll")
        .show(ui, |ui| {
            render_file_tree(ui, &tree, &local_root, "", &mut action, &mut open_viewer);
        });
    if let Some(v) = open_viewer {
        state.viewing_file = Some(v);
    }
    if let Some((rel, content)) = state.viewing_file.clone() {
        let mut open = true;
        egui::Window::new(format!("📄 仓库文件预览: {rel}"))
            .open(&mut open)
            .default_size([640.0, 460.0])
            .resizable(true)
            .show(ui.ctx(), |ui| {
                ScrollArea::both().show(ui, |ui| {
                    ui.monospace(&content);
                });
            });
        if !open {
            state.viewing_file = None;
        }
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
            if ui.button("🚀 启动 LAN Git Smart HTTP 服务").clicked() {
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
                match rt.block_on(start_lan_share(cfg)) {
                    Ok(h) => {
                        state.cached_local_ips = get_local_ips();
                        state.feedback = Some((
                            true,
                            format!("LAN 服务已启动：http://{}", h.bound_addr),
                        ));
                        state.lan_handle = Some(h);
                    }
                    Err(e) => state.feedback = Some((false, e)),
                }
            }
        } else {
            if ui.button("⏹ 停止 LAN 服务").clicked() {
                if let Some(mut h) = state.lan_handle.take() {
                    h.stop();
                }
                state.feedback = Some((true, "LAN 服务已停止".to_string()));
            }
            if ui.small_button("🔄 刷新本机 IP").clicked() {
                state.cached_local_ips = get_local_ips();
            }
        }
    });

    if let Some(handle) = &state.lan_handle {
        if state.cached_local_ips.is_empty() {
            state.cached_local_ips = get_local_ips();
        }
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

fn show_memo_tab(ui: &mut Ui, state: &mut GitLibraryState, settings: &AppSettings) {
    let Some(repo) = state.repo(settings) else {
        ui.weak("请先在「同步」标签选择本地 Git 仓库。");
        return;
    };

    // Locked system username (matches Python getpass.getuser() — cannot impersonate other authors)
    let locked_user = state.memo_author.clone();
    ui.horizontal(|ui| {
        ui.label("当前系统用户 (已锁定):");
        ui.colored_label(BRAND_TEAL, RichText::new(&locked_user).strong());
        ui.separator();
        ui.label("搜索:");
        ui.add(TextEdit::singleline(&mut state.memo_search).desired_width(180.0));
        if ui
            .add_enabled(!state.running, egui::Button::new("🔄 刷新留言"))
            .clicked()
        {
            state.refresh_async(settings);
        }
    });

    if let Some(ref pid) = state.memo_reply_to.clone() {
        ui.horizontal(|ui| {
            ui.colored_label(BRAND_TEAL, format!("正在回复留言 {pid}"));
            if ui.small_button("取消回复").clicked() {
                state.memo_reply_to = None;
            }
        });
    }

    ui.horizontal(|ui| {
        let input_resp = ui.add(
            TextEdit::singleline(&mut state.memo_input)
                .hint_text("输入团队留言（回车发送；仅提交 .collaboration_memo.json 并同步远端）...")
                .desired_width(400.0),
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
    let q = state.memo_search.trim().to_lowercase();

    // Build recursive arbitrary-depth thread forest and paginate top-level threads 20/page
    fn thread_matches(node: &MemoThreadNode, q: &str) -> bool {
        if q.is_empty() {
            return true;
        }
        node.entry.content.to_lowercase().contains(q)
            || node.entry.author.to_lowercase().contains(q)
            || node.replies.iter().any(|r| thread_matches(r, q))
    }
    let forest = build_memo_threads(&state.memos);
    let filtered_roots: Vec<MemoThreadNode> = forest
        .into_iter()
        .filter(|root| thread_matches(root, &q))
        .collect();

    const PAGE_SIZE: usize = 20;
    let total_pages = (filtered_roots.len() + PAGE_SIZE - 1).max(1) / PAGE_SIZE;
    if state.memo_page >= total_pages {
        state.memo_page = total_pages.saturating_sub(1);
    }
    let start = state.memo_page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(filtered_roots.len());

    let mut save_edit: Option<(String, String)> = None;

    ScrollArea::vertical()
        .id_salt("git_memo_scroll")
        .max_height(260.0)
        .show(ui, |ui| {
            for root in &filtered_roots[start..end] {
                for (depth, entry) in root.flatten() {
                    render_memo_row(ui, entry, depth, &locked_user, state, &mut save_edit);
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
                filtered_roots.len()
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

fn render_memo_row(
    ui: &mut Ui,
    m: &MemoEntry,
    depth: usize,
    locked_user: &str,
    state: &mut GitLibraryState,
    save_edit: &mut Option<(String, String)>,
) {
    ui.horizontal_wrapped(|ui| {
        if depth > 0 {
            ui.add_space((depth as f32) * 22.0);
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
        if state.memo_edit_id.as_deref() == Some(m.id.as_str()) {
            ui.add(TextEdit::singleline(&mut state.memo_edit_draft).desired_width(240.0));
            if ui.small_button("保存").clicked() {
                *save_edit = Some((m.id.clone(), state.memo_edit_draft.clone()));
            }
            if ui.small_button("取消").clicked() {
                state.memo_edit_id = None;
            }
        } else {
            ui.label(&m.content);
            if ui.small_button("回复").clicked() {
                state.memo_reply_to = Some(m.id.clone());
            }
            if m.author == locked_user {
                if ui.small_button("✏").clicked() {
                    state.memo_edit_id = Some(m.id.clone());
                    state.memo_edit_draft = m.content.clone();
                }
                if ui.small_button("🗑").clicked() {
                    let preview: String = m.content.chars().take(30).collect();
                    state.pending_confirm = Some(PendingConfirm::DeleteMemo {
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
    egui::Window::new("⚠ 操作确认")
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
