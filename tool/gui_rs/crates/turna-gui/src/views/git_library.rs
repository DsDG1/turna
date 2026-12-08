//! Git Resource Library view: Remote Sync / Branches / Conflict 3-way,
//! LAN Smart HTTP Server, and Threaded Team Memo Board.
//!
//! Mirrors `tool/gui/src/dialogs/git_library/`.

use std::path::PathBuf;

use egui::{RichText, ScrollArea, TextEdit, Ui};
use tokio::runtime::Runtime;
use turna_course_core::CourseStore;
use turna_git::{
    current_system_username, delete_memo_authorized, load_memos, post_memo_and_sync,
    start_lan_share, CommitInfo, ConflictStrategy, GitRepo, LanShareConfig, LanShareHandle,
    MemoEntry,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSubTab {
    Sync,
    LanShare,
    Memo,
}

pub struct GitLibraryState {
    pub sub_tab: GitSubTab,
    pub repo_dir: String,
    pub remote_url: String,
    pub commit_msg: String,
    pub new_branch: String,
    pub branches: Vec<String>,
    pub current_branch: String,
    pub commits: Vec<CommitInfo>,
    pub status_text: String,
    pub diff_stat: String,
    pub pull_conflict: bool,
    pub notice: Option<(String, bool)>,
    // LAN Smart HTTP
    pub lan_cfg: LanShareConfig,
    pub lan_handle: Option<LanShareHandle>,
    // Team Memo Board
    pub memos: Vec<MemoEntry>,
    pub memo_search: String,
    pub memo_input: String,
    pub reply_to_id: Option<String>,
}

impl Default for GitLibraryState {
    fn default() -> Self {
        Self {
            sub_tab: GitSubTab::Sync,
            repo_dir: String::new(),
            remote_url: String::new(),
            commit_msg: "chore: update course resources".to_string(),
            new_branch: String::new(),
            branches: Vec::new(),
            current_branch: String::new(),
            commits: Vec::new(),
            status_text: String::new(),
            diff_stat: String::new(),
            pull_conflict: false,
            notice: None,
            lan_cfg: LanShareConfig::default(),
            lan_handle: None,
            memos: Vec::new(),
            memo_search: String::new(),
            memo_input: String::new(),
            reply_to_id: None,
        }
    }
}

impl GitLibraryState {
    fn repo(&self) -> Option<GitRepo> {
        let p = PathBuf::from(self.repo_dir.trim());
        if p.as_os_str().is_empty() {
            return None;
        }
        let r = GitRepo::new(p);
        if r.is_git_repo() { Some(r) } else { None }
    }

    pub fn refresh_repo(&mut self) {
        let Some(r) = self.repo() else {
            return;
        };
        self.current_branch = r.current_branch().unwrap_or_default();
        self.branches = r.list_branches().unwrap_or_default();
        self.status_text = r.status_short().unwrap_or_default();
        self.diff_stat = r.diff_stat_head().unwrap_or_default();
        self.commits = r.recent_commits(15).unwrap_or_default();
        self.memos = load_memos(&r.dir);
    }
}

pub fn show_git_library_view(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut GitLibraryState,
    rt: &Runtime,
) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.sub_tab, GitSubTab::Sync, "🔄 远程协作 / 同步");
        ui.selectable_value(&mut state.sub_tab, GitSubTab::LanShare, "📡 局域网 Smart HTTP");
        ui.selectable_value(&mut state.sub_tab, GitSubTab::Memo, "💬 团队留言板");
    });
    ui.separator();

    ui.horizontal(|ui| {
        ui.label("本地 Git 目录:");
        ui.add(TextEdit::singleline(&mut state.repo_dir).desired_width(300.0));
        if ui.button("选择...").clicked() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.repo_dir = dir.display().to_string();
                state.lan_cfg.repo_dir = dir;
                state.refresh_repo();
            }
        }
        if ui.button("刷新状态").clicked() {
            state.refresh_repo();
        }
    });

    if let Some((msg, is_err)) = &state.notice {
        ui.colored_label(if *is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
    }
    ui.separator();

    match state.sub_tab {
        GitSubTab::Sync => show_sync_tab(ui, store, state),
        GitSubTab::LanShare => show_lan_tab(ui, state, rt),
        GitSubTab::Memo => show_memo_tab(ui, state),
    }
}

fn show_sync_tab(ui: &mut Ui, store: &mut CourseStore, state: &mut GitLibraryState) {
    ui.horizontal(|ui| {
        ui.label("远程 URL:");
        ui.add(
            TextEdit::singleline(&mut state.remote_url)
                .hint_text("https://... 或 ssh://...")
                .desired_width(280.0),
        );
        if ui.button("克隆到本地目录").clicked() {
            let target = PathBuf::from(state.repo_dir.trim());
            match GitRepo::clone_from(state.remote_url.trim(), &target) {
                Ok(_) => {
                    state.notice = Some(("克隆成功".to_string(), false));
                    state.refresh_repo();
                }
                Err(e) => state.notice = Some((e.to_string(), true)),
            }
        }
    });

    let Some(repo) = state.repo() else {
        ui.weak("请选择一个已初始化的本地 Git 目录，或填写 URL 与目标目录后点击克隆。");
        return;
    };

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("当前分支: {}", state.current_branch)).strong().color(BRAND_TEAL));
        ui.add(TextEdit::singleline(&mut state.new_branch).hint_text("新分支名").desired_width(120.0));
        if ui.small_button("新建并切换").clicked() && !state.new_branch.trim().is_empty() {
            match repo.create_branch(state.new_branch.trim()) {
                Ok(_) => {
                    state.new_branch.clear();
                    state.refresh_repo();
                    state.notice = Some(("已新建并切换分支".to_string(), false));
                }
                Err(e) => state.notice = Some((e.to_string(), true)),
            }
        }
        if ui.button("⬇ 拉取 (ff-only)").clicked() {
            match repo.pull_ff_only() {
                Ok(out) => {
                    state.pull_conflict = false;
                    state.notice = Some((format!("拉取完成: {out}"), false));
                    state.refresh_repo();
                }
                Err(e) => {
                    state.pull_conflict = true;
                    state.notice = Some((format!("ff-only 拉取冲突，请选择下方解决策略: {e}"), true));
                }
            }
        }
        if ui
            .add_enabled(store.is_loaded(), egui::Button::new("🔁 双向同步资源池"))
            .clicked()
        {
            store.push_undo();
            let lang = store.bundle.index.language.clone();
            match repo.sync_resources_with_course(&mut store.bundle, &lang) {
                Ok(msg) => {
                    state.notice = Some((msg, false));
                    state.refresh_repo();
                }
                Err(e) => {
                    store.undo();
                    state.notice = Some((e.to_string(), true));
                }
            }
        }
    });

    if state.pull_conflict {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.colored_label(WARN_AMBER, "⚠ 拉取冲突三选一：");
            ui.horizontal(|ui| {
                if ui.button("1. Rebase").clicked() {
                    match repo.resolve_pull_conflict(ConflictStrategy::Rebase) {
                        Ok(m) => {
                            state.pull_conflict = false;
                            state.notice = Some((m, false));
                        }
                        Err(e) => state.notice = Some((e.to_string(), true)),
                    }
                    state.refresh_repo();
                }
                if ui.button("2. Stash + Pull + Pop").clicked() {
                    match repo.resolve_pull_conflict(ConflictStrategy::StashPullPop) {
                        Ok(m) => {
                            state.pull_conflict = false;
                            state.notice = Some((m, false));
                        }
                        Err(e) => state.notice = Some((e.to_string(), true)),
                    }
                    state.refresh_repo();
                }
                if ui.button("3. 放弃").clicked() {
                    let _ = repo.resolve_pull_conflict(ConflictStrategy::Abort);
                    state.pull_conflict = false;
                }
            });
        });
    }

    ui.horizontal(|ui| {
        ui.label("提交说明:");
        ui.add(TextEdit::singleline(&mut state.commit_msg).desired_width(280.0));
        if ui.button("⬆ 提交并推送").clicked() {
            match repo.commit_and_push(state.commit_msg.trim()) {
                Ok(_) => {
                    state.notice = Some(("提交并推送成功".to_string(), false));
                    state.refresh_repo();
                }
                Err(e) => state.notice = Some((e.to_string(), true)),
            }
        }
    });

    ui.separator();
    ui.columns(2, |cols| {
        cols[0].label(RichText::new("工作树变更 & Diff Stat").strong());
        ScrollArea::vertical()
            .max_height(200.0)
            .id_salt("git_status_scroll")
            .show(&mut cols[0], |ui| {
                if state.status_text.is_empty() {
                    ui.weak("工作树干净");
                } else {
                    ui.monospace(&state.status_text);
                }
                if !state.diff_stat.is_empty() {
                    ui.separator();
                    ui.monospace(&state.diff_stat);
                }
            });

        cols[1].label(RichText::new("最近提交历史").strong());
        ScrollArea::vertical()
            .max_height(200.0)
            .id_salt("git_log_scroll")
            .show(&mut cols[1], |ui| {
                for c in &state.commits {
                    ui.horizontal(|ui| {
                        ui.monospace(&c.hash);
                        ui.weak(&c.date);
                        ui.label(&c.subject);
                    });
                }
            });
    });
}

fn show_lan_tab(ui: &mut Ui, state: &mut GitLibraryState, rt: &Runtime) {
    ui.horizontal(|ui| {
        ui.label("绑定地址:");
        ui.selectable_value(&mut state.lan_cfg.bind_addr, "127.0.0.1".to_string(), "127.0.0.1 (仅本机)");
        ui.selectable_value(&mut state.lan_cfg.bind_addr, "0.0.0.0".to_string(), "0.0.0.0 (局域网)");
        ui.label("端口:");
        ui.add(egui::DragValue::new(&mut state.lan_cfg.port).range(1024..=65535));
        ui.checkbox(&mut state.lan_cfg.read_only, "只读模式 (禁 push)");
    });
    ui.horizontal(|ui| {
        ui.label("访问令牌 (可选):");
        ui.add(
            TextEdit::singleline(&mut state.lan_cfg.access_token)
                .password(true)
                .desired_width(200.0),
        );
    });

    ui.add_space(6.0);
    if let Some(handle) = &mut state.lan_handle {
        ui.colored_label(
            SUCCESS_GREEN,
            format!("🟢 运行中：http://{}", handle.bound_addr),
        );
        if ui.button("⏹ 停止局域网共享").clicked() {
            handle.stop();
            state.lan_handle = None;
            return;
        }
        let peers = handle.active_peers();
        ui.label(format!("在线协作者 IP ({} 人): {}", peers.len(), peers.join(", ")));
        ui.separator();
        ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            for line in handle.recent_logs() {
                ui.monospace(line);
            }
        });
    } else if ui.button("▶ 启动 LAN Git Smart HTTP 服务").clicked() {
        state.lan_cfg.repo_dir = PathBuf::from(state.repo_dir.trim());
        if !state.lan_cfg.repo_dir.is_dir() {
            state.notice = Some(("请先选择有效的本地 Git 目录".to_string(), true));
        } else {
            let cfg = state.lan_cfg.clone();
            match rt.block_on(start_lan_share(cfg)) {
                Ok(h) => {
                    state.notice = Some((format!("LAN 服务已启动: http://{}", h.bound_addr), false));
                    state.lan_handle = Some(h);
                }
                Err(e) => state.notice = Some((e, true)),
            }
        }
    }
}

fn show_memo_tab(ui: &mut Ui, state: &mut GitLibraryState) {
    let Some(repo) = state.repo() else {
        ui.weak("请先选择有效的本地 Git 目录以加载团队留言板。");
        return;
    };
    let me = current_system_username();

    ui.horizontal(|ui| {
        ui.label("🔍 搜索留言:");
        ui.add(TextEdit::singleline(&mut state.memo_search).desired_width(220.0));
        ui.weak(format!("当前用户: {me}"));
    });

    ui.horizontal(|ui| {
        if let Some(pid) = &state.reply_to_id {
            ui.colored_label(BRAND_TEAL, format!("回复 #{pid}"));
            if ui.small_button("取消回复").clicked() {
                state.reply_to_id = None;
            }
        }
        ui.add(
            TextEdit::singleline(&mut state.memo_input)
                .hint_text("输入团队协作留言（发送时自动 pull --rebase 并推送）...")
                .desired_width(340.0),
        );
        if ui.button("发送").clicked() && !state.memo_input.trim().is_empty() {
            let text = std::mem::take(&mut state.memo_input);
            let pid = state.reply_to_id.take();
            match post_memo_and_sync(&repo, &me, &text, pid) {
                Ok(_) => {
                    state.memos = load_memos(&repo.dir);
                    state.notice = Some(("留言已发送".to_string(), false));
                }
                Err(e) => state.notice = Some((e.to_string(), true)),
            }
        }
    });
    ui.separator();

    let q = state.memo_search.trim().to_lowercase();
    let mut del_id: Option<String> = None;

    ScrollArea::vertical()
        .max_height(260.0)
        .id_salt("memo_board_scroll")
        .show(ui, |ui| {
            let roots: Vec<&MemoEntry> = state
                .memos
                .iter()
                .filter(|m| m.parent_id.is_none())
                .filter(|m| {
                    q.is_empty()
                        || m.content.to_lowercase().contains(&q)
                        || m.author.to_lowercase().contains(&q)
                })
                .collect();
            for m in roots {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(&m.author);
                        ui.weak(&m.created_at);
                        ui.monospace(&m.id);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if m.author == me && ui.small_button("🗑").clicked() {
                                del_id = Some(m.id.clone());
                            }
                            if ui.small_button("回复").clicked() {
                                state.reply_to_id = Some(m.id.clone());
                            }
                        });
                    });
                    ui.label(&m.content);
                    for reply in state
                        .memos
                        .iter()
                        .filter(|r| r.parent_id.as_deref() == Some(&m.id))
                    {
                        ui.horizontal(|ui| {
                            ui.add_space(18.0);
                            ui.colored_label(BRAND_TEAL, format!("↳ {} ({}):", reply.author, reply.created_at));
                            ui.label(&reply.content);
                        });
                    }
                });
                ui.add_space(4.0);
            }
        });

    if let Some(id) = del_id {
        if delete_memo_authorized(&repo.dir, &id, &me).unwrap_or(false) {
            state.memos = load_memos(&repo.dir);
        }
    }
}
