//! Git Resource Library view (4th tab in Resources):
//! - Async background Git worker (zero UI thread freeze)
//! - Saved Remotes catalog (CRUD + quick-fill)
//! - Sync & Pull Conflict 3-way resolver + Fetch + 3-table resource pool sync + Copy to assets
//! - Branches (create, checkout, delete) & Commit History (Reset --soft, Revert)
//! - Repository File Browser
//! - LAN Smart HTTP server (with allowed_ips, local LAN IP list, copy URL)
//! - Threaded Team Memo Board (compatible `.collaboration_memo.json`, edit, delete+sync, 20/page pagination)

use std::path::PathBuf;
use std::sync::mpsc;

use chrono::Local;
use egui::{RichText, ScrollArea, TextEdit, Ui};
use tokio::runtime::Runtime;
use turna_course_core::CourseStore;
use turna_git::{
    current_system_username, delete_memo_and_sync, edit_memo_and_sync, get_local_ips, load_memos,
    load_saved_remotes, post_memo_and_sync, redact_url_secrets, save_saved_remotes,
    start_lan_share, CommitInfo, ConflictStrategy, GitRepo, LanShareConfig, LanShareHandle,
    MemoEntry, SavedRemote,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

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

struct GitJobDone {
    ok: bool,
    message: String,
    refresh_repo: bool,
    open_dir: Option<PathBuf>,
    pull_conflict: bool,
}

pub struct GitLibraryState {
    pub sub_tab: GitSubTab,
    pub remote_url: String,
    pub remote_name: String,
    pub local_dir: String,
    pub commit_message: String,
    pub new_branch_name: String,
    pub current_branch: String,
    pub branches: Vec<String>,
    pub status_short: String,
    pub diff_stat: String,
    pub commits: Vec<CommitInfo>,
    pub repo_files: Vec<String>,
    pub file_filter: String,
    pub pull_conflict: bool,

    // Saved remotes catalog
    pub remotes_catalog_path: PathBuf,
    pub saved_remotes: Vec<SavedRemote>,
    pub remotes_loaded: bool,

    // Async worker
    pub running: bool,
    rx: Option<mpsc::Receiver<GitJobDone>>,

    // LAN share
    pub lan_cfg: LanShareConfig,
    pub lan_allowed_ips_input: String,
    pub lan_handle: Option<LanShareHandle>,

    // Memo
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
            commit_message: "chore: update course resources".to_string(),
            new_branch_name: String::new(),
            current_branch: String::new(),
            branches: Vec::new(),
            status_short: String::new(),
            diff_stat: String::new(),
            commits: Vec::new(),
            repo_files: Vec::new(),
            file_filter: String::new(),
            pull_conflict: false,
            remotes_catalog_path: data_root.join("git_remotes.json"),
            saved_remotes: Vec::new(),
            remotes_loaded: false,
            running: false,
            rx: None,
            lan_cfg: LanShareConfig::default(),
            lan_allowed_ips_input: String::new(),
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
    fn repo(&self) -> Option<GitRepo> {
        let trimmed = self.local_dir.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(GitRepo::new(trimmed))
        }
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

    fn poll_job(&mut self) {
        if let Some(rx) = &self.rx {
            if let Ok(done) = rx.try_recv() {
                self.running = false;
                self.rx = None;
                self.pull_conflict = done.pull_conflict;
                self.feedback = Some((done.ok, done.message));
                if let Some(dir) = done.open_dir {
                    self.local_dir = dir.display().to_string();
                }
                if done.refresh_repo {
                    self.refresh();
                }
            }
        }
    }

    pub fn refresh(&mut self) {
        let Some(repo) = self.repo() else {
            return;
        };
        if !repo.is_git_repo() {
            return;
        }
        self.current_branch = repo.current_branch().unwrap_or_default();
        self.branches = repo.list_branches().unwrap_or_default();
        self.status_short = repo.status_short().unwrap_or_default();
        self.diff_stat = repo.diff_stat_head().unwrap_or_default();
        self.commits = repo.recent_commits(25).unwrap_or_default();
        self.repo_files = repo.list_files();
        self.memos = load_memos(&repo.dir);
    }
}

pub fn show_git_library_view(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut GitLibraryState,
    rt: &Runtime,
) {
    state.poll_job();
    if state.running {
        ui.ctx().request_repaint();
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

    match state.sub_tab {
        GitSubTab::Sync => show_sync_tab(ui, store, state),
        GitSubTab::Remotes => show_remotes_tab(ui, store, state),
        GitSubTab::Branches => show_branches_tab(ui, state),
        GitSubTab::Files => show_files_tab(ui, store, state),
        GitSubTab::LanShare => show_lan_share_tab(ui, state, rt),
        GitSubTab::Memo => show_memo_tab(ui, state),
    }
}

fn show_sync_tab(ui: &mut Ui, store: &mut CourseStore, state: &mut GitLibraryState) {
    ui.horizontal(|ui| {
        ui.label("本地 Git 仓库:");
        ui.add(
            TextEdit::singleline(&mut state.local_dir)
                .hint_text("选择已有 Git 克隆目录或目标目录...")
                .desired_width(340.0),
        );
        if ui.button("📂 浏览").clicked() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.local_dir = dir.display().to_string();
                state.refresh();
            }
        }
        if ui.button("🔄 刷新").clicked() {
            state.refresh();
        }
        if let Some(repo) = state.repo() {
            if repo.dir.join("index.json").is_file()
                && ui.button("📖 在编辑器打开此库").clicked()
            {
                match store.load(&repo.dir) {
                    Ok(()) => {
                        state.feedback = Some((
                            true,
                            format!("已在编辑器打开克隆库：{}", repo.dir.display()),
                        ));
                    }
                    Err(e) => {
                        state.feedback = Some((false, format!("打开失败: {e}")));
                    }
                }
            }
        }
    });

    ui.horizontal(|ui| {
        ui.label("远程 URL:");
        ui.add(
            TextEdit::singleline(&mut state.remote_url)
                .hint_text("https://... 或 http://<lan-ip>:8765/...")
                .desired_width(340.0),
        );
        if ui
            .add_enabled(!state.running, egui::Button::new("⬇ 克隆到此目录"))
            .clicked()
        {
            let url = state.remote_url.trim().to_string();
            let dir = state.local_dir.trim().to_string();
            if !url.is_empty() && !dir.is_empty() {
                state.spawn_job(move || match GitRepo::clone_from(&url, &dir) {
                    Ok(repo) => GitJobDone {
                        ok: true,
                        message: format!("克隆成功：{}", redact_url_secrets(&url)),
                        refresh_repo: true,
                        open_dir: Some(repo.dir),
                        pull_conflict: false,
                    },
                    Err(e) => GitJobDone {
                        ok: false,
                        message: e.to_string(),
                        refresh_repo: false,
                        open_dir: None,
                        pull_conflict: false,
                    },
                });
            }
        }
    });

    let Some(repo) = state.repo() else {
        ui.weak("请先选择本地 Git 仓库目录。");
        return;
    };
    if !repo.is_git_repo() {
        ui.colored_label(WARN_AMBER, "当前目录尚未初始化为 Git 仓库（缺少 .git）。");
        return;
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            BRAND_TEAL,
            RichText::new(format!("当前分支: {}", state.current_branch)).strong(),
        );
        if ui
            .add_enabled(!state.running, egui::Button::new("🔍 检查更新 (fetch)"))
            .clicked()
        {
            let r = repo.clone();
            state.spawn_job(move || match r.fetch() {
                Ok(out) => GitJobDone {
                    ok: true,
                    message: if out.is_empty() {
                        "fetch 完成".to_string()
                    } else {
                        out
                    },
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
                Err(e) => GitJobDone {
                    ok: false,
                    message: e.to_string(),
                    refresh_repo: false,
                    open_dir: None,
                    pull_conflict: false,
                },
            });
        }
        if ui
            .add_enabled(!state.running, egui::Button::new("⬇ 拉取 (pull --ff-only)"))
            .clicked()
        {
            let r = repo.clone();
            state.spawn_job(move || match r.pull_ff_only() {
                Ok(out) => GitJobDone {
                    ok: true,
                    message: if out.is_empty() {
                        "已是最新".to_string()
                    } else {
                        out
                    },
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
                Err(e) => GitJobDone {
                    ok: false,
                    message: format!("快进拉取冲突，请选择冲突处理策略：{e}"),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: true,
                },
            });
        }
        if ui
            .button("🔁 三表双向同步 (vocab/expr/grammar)")
            .clicked()
        {
            let lang = store.bundle.index.language.clone();
            store.push_undo();
            match repo.sync_resources_with_course(&mut store.bundle, &lang) {
                Ok(msg) => {
                    state.feedback = Some((true, msg));
                    state.refresh();
                }
                Err(e) => {
                    store.undo();
                    state.feedback = Some((false, e.to_string()));
                }
            }
        }
        if ui.button("📦 复制到 assets/courses").clicked() {
            if let Some(course_dir) = &store.course_dir {
                if let Some(root) = course_dir
                    .ancestors()
                    .find(|a| a.join("assets/courses").is_dir())
                {
                    let lang = store.bundle.index.language.clone();
                    match repo.copy_to_assets(&root.join("assets/courses"), &lang) {
                        Ok(n) => {
                            state.feedback = Some((
                                true,
                                format!("已复制 {n} 个 JSON 文件至 assets/courses/{lang}/"),
                            ));
                        }
                        Err(e) => state.feedback = Some((false, e.to_string())),
                    }
                } else {
                    state.feedback = Some((false, "未找到 assets/courses 目录".to_string()));
                }
            }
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
                    if ui.add_enabled(!state.running, egui::Button::new(label)).clicked() {
                        let r = repo.clone();
                        state.spawn_job(move || match r.resolve_pull_conflict(strat) {
                            Ok(msg) => GitJobDone {
                                ok: true,
                                message: msg,
                                refresh_repo: true,
                                open_dir: None,
                                pull_conflict: false,
                            },
                            Err(e) => GitJobDone {
                                ok: false,
                                message: e.to_string(),
                                refresh_repo: true,
                                open_dir: None,
                                pull_conflict: true,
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
            .add_enabled(!state.running, egui::Button::new("⬆ 提交并推送"))
            .clicked()
        {
            let r = repo.clone();
            let msg = state.commit_message.clone();
            state.spawn_job(move || match r.commit_and_push(&msg) {
                Ok(out) => GitJobDone {
                    ok: true,
                    message: if out.is_empty() {
                        "推送成功".to_string()
                    } else {
                        out
                    },
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
                Err(e) => GitJobDone {
                    ok: false,
                    message: e.to_string(),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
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
}

fn show_remotes_tab(ui: &mut Ui, store: &CourseStore, state: &mut GitLibraryState) {
    ui.horizontal(|ui| {
        ui.label("名称:");
        ui.add(TextEdit::singleline(&mut state.remote_name).desired_width(120.0));
        ui.label("URL:");
        ui.add(TextEdit::singleline(&mut state.remote_url).desired_width(240.0));
        if ui.button("⭐ 保存当前远程配置").clicked() {
            let name = if state.remote_name.trim().is_empty() {
                format!("remote-{}", state.saved_remotes.len() + 1)
            } else {
                state.remote_name.trim().to_string()
            };
            let entry = SavedRemote {
                name,
                url: state.remote_url.trim().to_string(),
                local_dir: state.local_dir.trim().to_string(),
                language: store.bundle.index.language.clone(),
                last_synced_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
            };
            state.saved_remotes.push(entry);
            let _ = save_saved_remotes(&state.remotes_catalog_path, &state.saved_remotes);
            state.remote_name.clear();
            state.feedback = Some((true, "已保存远程目录配置".to_string()));
        }
    });
    ui.separator();

    let mut rm_idx = None;
    let mut use_idx = None;
    ScrollArea::vertical()
        .id_salt("git_saved_remotes_scroll")
        .show(ui, |ui| {
            if state.saved_remotes.is_empty() {
                ui.weak("尚无已保存远程目录，在上方输入名称和 URL 后保存即可快速切换。");
            }
            for (idx, r) in state.saved_remotes.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.strong(&r.name);
                    ui.monospace(redact_url_secrets(&r.url));
                    ui.weak(&r.local_dir);
                    ui.weak(&r.last_synced_at);
                    if ui.small_button("连接/回填").clicked() {
                        use_idx = Some(idx);
                    }
                    if ui.small_button("🗑").clicked() {
                        rm_idx = Some(idx);
                    }
                });
            }
        });

    if let Some(i) = use_idx {
        let r = state.saved_remotes[i].clone();
        state.remote_url = r.url;
        state.local_dir = r.local_dir;
        state.sub_tab = GitSubTab::Sync;
        state.refresh();
    } else if let Some(i) = rm_idx {
        state.saved_remotes.remove(i);
        let _ = save_saved_remotes(&state.remotes_catalog_path, &state.saved_remotes);
    }
}

fn show_branches_tab(ui: &mut Ui, state: &mut GitLibraryState) {
    let Some(repo) = state.repo() else {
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
                Ok(_) => GitJobDone {
                    ok: true,
                    message: format!("已切换至新分支 {name}"),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
                Err(e) => GitJobDone {
                    ok: false,
                    message: e.to_string(),
                    refresh_repo: false,
                    open_dir: None,
                    pull_conflict: false,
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
                if is_cur { BRAND_TEAL } else { ui.visuals().text_color() },
                if is_cur {
                    format!("● {b} (当前)")
                } else {
                    format!("  {b}")
                },
            );
            if !is_cur {
                if ui.add_enabled(!state.running, egui::Button::new("🔀 切换")).clicked() {
                    let r = repo.clone();
                    let name = b.clone();
                    state.spawn_job(move || match r.checkout_branch(&name) {
                        Ok(_) => GitJobDone {
                            ok: true,
                            message: format!("已切换至分支 {name}"),
                            refresh_repo: true,
                            open_dir: None,
                            pull_conflict: false,
                        },
                        Err(e) => GitJobDone {
                            ok: false,
                            message: e.to_string(),
                            refresh_repo: false,
                            open_dir: None,
                            pull_conflict: false,
                        },
                    });
                }
                if ui.add_enabled(!state.running, egui::Button::new("🗑 删除")).clicked() {
                    let r = repo.clone();
                    let name = b.clone();
                    state.spawn_job(move || match r.delete_branch(&name) {
                        Ok(_) => GitJobDone {
                            ok: true,
                            message: format!("已删除分支 {name}"),
                            refresh_repo: true,
                            open_dir: None,
                            pull_conflict: false,
                        },
                        Err(e) => GitJobDone {
                            ok: false,
                            message: e.to_string(),
                            refresh_repo: false,
                            open_dir: None,
                            pull_conflict: false,
                        },
                    });
                }
            }
        });
    }

    ui.separator();
    ui.label(RichText::new("最近提交历史（支持 Reset --soft / Revert）:").strong());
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
                        .on_hover_text("软回退到此次提交（保留工作区改动）")
                        .clicked()
                    {
                        let r = repo.clone();
                        let h = c.hash.clone();
                        state.spawn_job(move || match r.reset_to(&h, false) {
                            Ok(_) => GitJobDone {
                                ok: true,
                                message: format!("已 reset --soft 至 {h}"),
                                refresh_repo: true,
                                open_dir: None,
                                pull_conflict: false,
                            },
                            Err(e) => GitJobDone {
                                ok: false,
                                message: e.to_string(),
                                refresh_repo: false,
                                open_dir: None,
                                pull_conflict: false,
                            },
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
                            Ok(_) => GitJobDone {
                                ok: true,
                                message: format!("已 revert 提交 {h}"),
                                refresh_repo: true,
                                open_dir: None,
                                pull_conflict: false,
                            },
                            Err(e) => GitJobDone {
                                ok: false,
                                message: e.to_string(),
                                refresh_repo: false,
                                open_dir: None,
                                pull_conflict: false,
                            },
                        });
                    }
                });
            }
        });
}

fn show_files_tab(ui: &mut Ui, store: &mut CourseStore, state: &mut GitLibraryState) {
    ui.horizontal(|ui| {
        ui.label("🔍 过滤仓库文件:");
        ui.add(TextEdit::singleline(&mut state.file_filter).desired_width(240.0));
        if ui.button("🔄 刷新文件树").clicked() {
            state.refresh();
        }
    });
    ui.separator();
    let q = state.file_filter.trim().to_lowercase();
    let local_root = PathBuf::from(state.local_dir.trim());
    ScrollArea::vertical()
        .id_salt("git_files_browser_scroll")
        .show(ui, |ui| {
            for rel in &state.repo_files {
                if !q.is_empty() && !rel.to_lowercase().contains(&q) {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.monospace(rel);
                    if rel.ends_with("index.json") {
                        let parent = local_root.join(rel).parent().map(PathBuf::from);
                        if let Some(dir) = parent {
                            if ui.small_button("📖 打开此课程").clicked() {
                                match store.load(&dir) {
                                    Ok(()) => {
                                        state.feedback = Some((
                                            true,
                                            format!("已打开课程：{}", dir.display()),
                                        ));
                                    }
                                    Err(e) => state.feedback = Some((false, e.to_string())),
                                }
                            }
                        }
                    }
                });
            }
        });
}

fn show_lan_share_tab(ui: &mut Ui, state: &mut GitLibraryState, rt: &Runtime) {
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
            ui.checkbox(&mut state.lan_cfg.read_only, "只读共享（拦截 git-receive-pack）");
            ui.end_row();
        });

    ui.horizontal(|ui| {
        if state.lan_handle.is_none() {
            if ui.button("🚀 启动 LAN Git Smart HTTP 服务").clicked() {
                let mut cfg = state.lan_cfg.clone();
                cfg.repo_dir = PathBuf::from(state.local_dir.trim());
                cfg.allowed_ips = state
                    .lan_allowed_ips_input
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                match rt.block_on(start_lan_share(cfg)) {
                    Ok(h) => {
                        state.feedback = Some((
                            true,
                            format!("LAN 服务已启动：http://{}", h.bound_addr),
                        ));
                        state.lan_handle = Some(h);
                    }
                    Err(e) => state.feedback = Some((false, e)),
                }
            }
        } else if ui.button("⏹ 停止 LAN 服务").clicked() {
            if let Some(mut h) = state.lan_handle.take() {
                h.stop();
            }
            state.feedback = Some((true, "LAN 服务已停止".to_string()));
        }
    });

    if let Some(handle) = &state.lan_handle {
        ui.separator();
        let port = handle.bound_addr.port();
        ui.label(RichText::new("本机局域网共享地址:").strong().color(BRAND_TEAL));
        for ip in get_local_ips() {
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

fn show_memo_tab(ui: &mut Ui, state: &mut GitLibraryState) {
    let Some(repo) = state.repo() else {
        ui.weak("请先在「同步」标签选择本地 Git 仓库。");
        return;
    };

    ui.horizontal(|ui| {
        ui.label("当前用户:");
        ui.add(TextEdit::singleline(&mut state.memo_author).desired_width(120.0));
        ui.label("搜索:");
        ui.add(TextEdit::singleline(&mut state.memo_search).desired_width(180.0));
        if ui.button("🔄 刷新留言").clicked() {
            state.memos = load_memos(&repo.dir);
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
        ui.add(
            TextEdit::singleline(&mut state.memo_input)
                .hint_text("输入团队留言（写入 .collaboration_memo.json 并自动同步远端）...")
                .desired_width(400.0),
        );
        if ui
            .add_enabled(!state.running, egui::Button::new("发送并同步"))
            .clicked()
            && !state.memo_input.trim().is_empty()
        {
            let r = repo.clone();
            let author = state.memo_author.clone();
            let content = state.memo_input.clone();
            let parent = state.memo_reply_to.clone();
            state.memo_input.clear();
            state.memo_reply_to = None;
            state.spawn_job(move || match post_memo_and_sync(&r, &author, &content, parent) {
                Ok(_) => GitJobDone {
                    ok: true,
                    message: "留言已发布并同步".to_string(),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
                Err(e) => GitJobDone {
                    ok: false,
                    message: e.to_string(),
                    refresh_repo: true,
                    open_dir: None,
                    pull_conflict: false,
                },
            });
        }
    });

    ui.separator();
    let q = state.memo_search.trim().to_lowercase();
    let filtered: Vec<MemoEntry> = state
        .memos
        .iter()
        .filter(|m| {
            q.is_empty()
                || m.content.to_lowercase().contains(&q)
                || m.author.to_lowercase().contains(&q)
        })
        .cloned()
        .collect();

    const PAGE_SIZE: usize = 20;
    let total_pages = (filtered.len() + PAGE_SIZE - 1).max(1) / PAGE_SIZE;
    if state.memo_page >= total_pages {
        state.memo_page = total_pages.saturating_sub(1);
    }

    let start = state.memo_page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(filtered.len());

    let mut delete_id = None;
    let mut save_edit: Option<(String, String)> = None;
    ScrollArea::vertical()
        .id_salt("git_memo_scroll")
        .max_height(260.0)
        .show(ui, |ui| {
            for m in &filtered[start..end] {
                let indent = if m.parent_id.is_some() { 24.0 } else { 0.0 };
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.strong(&m.author);
                    ui.weak(&m.created_at);
                    if state.memo_edit_id.as_deref() == Some(m.id.as_str()) {
                        ui.add(TextEdit::singleline(&mut state.memo_edit_draft).desired_width(240.0));
                        if ui.small_button("保存").clicked() {
                            save_edit = Some((m.id.clone(), state.memo_edit_draft.clone()));
                        }
                        if ui.small_button("取消").clicked() {
                            state.memo_edit_id = None;
                        }
                    } else {
                        ui.label(&m.content);
                        if ui.small_button("回复").clicked() {
                            state.memo_reply_to = Some(m.id.clone());
                        }
                        if m.author == state.memo_author {
                            if ui.small_button("✏").clicked() {
                                state.memo_edit_id = Some(m.id.clone());
                                state.memo_edit_draft = m.content.clone();
                            }
                            if ui.small_button("🗑").clicked() {
                                delete_id = Some(m.id.clone());
                            }
                        }
                    }
                });
            }
        });

    if total_pages > 1 {
        ui.horizontal(|ui| {
            if ui.add_enabled(state.memo_page > 0, egui::Button::new("⬅ 上一页")).clicked() {
                state.memo_page -= 1;
            }
            ui.label(format!("第 {} / {} 页", state.memo_page + 1, total_pages));
            if ui
                .add_enabled(state.memo_page + 1 < total_pages, egui::Button::new("下一页 ➡"))
                .clicked()
            {
                state.memo_page += 1;
            }
        });
    }

    if let Some((mid, content)) = save_edit {
        state.memo_edit_id = None;
        let r = repo.clone();
        let actor = state.memo_author.clone();
        state.spawn_job(move || match edit_memo_and_sync(&r, &mid, &actor, &content) {
            Ok(true) => GitJobDone {
                ok: true,
                message: "留言已更新并同步".to_string(),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
            },
            Ok(false) => GitJobDone {
                ok: false,
                message: "仅作者本人可编辑此留言".to_string(),
                refresh_repo: false,
                open_dir: None,
                pull_conflict: false,
            },
            Err(e) => GitJobDone {
                ok: false,
                message: e.to_string(),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
            },
        });
    } else if let Some(mid) = delete_id {
        let r = repo.clone();
        let actor = state.memo_author.clone();
        state.spawn_job(move || match delete_memo_and_sync(&r, &mid, &actor) {
            Ok(true) => GitJobDone {
                ok: true,
                message: "留言已删除并同步远端".to_string(),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
            },
            Ok(false) => GitJobDone {
                ok: false,
                message: "仅作者本人可删除此留言".to_string(),
                refresh_repo: false,
                open_dir: None,
                pull_conflict: false,
            },
            Err(e) => GitJobDone {
                ok: false,
                message: e.to_string(),
                refresh_repo: true,
                open_dir: None,
                pull_conflict: false,
            },
        });
    }
}
