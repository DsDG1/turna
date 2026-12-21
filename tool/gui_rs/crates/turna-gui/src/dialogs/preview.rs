//! Course Web Preview & Reviewer Feedback Dialog:
//! - Remote SSH Preview RPC publish (`publish` single section / `publish-course` whole course / `feedback` pull)
//! - Persistent `.preview_state.json` (preview_id, url, revision, hash, pending_feedback_ids, handled_feedback_ids)
//! - Built-in local HTTP interactive review server (chunk-safe POST + live bundle hot-update)
//! - Safe feedback-to-prompt builder with `item_key`, submitted snapshots, and prompt-injection guard
//! - Auto-republish after AI revision; marks feedback handled ONLY after republish succeeds
//! - Static HTML export & SCP publish
//!
//! Mirrors `retired-python-gui/src/widgets/course_preview_dialog.py`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc;

use egui::{ComboBox, RichText, ScrollArea, TextEdit};
use tokio::runtime::Runtime;
use turna_course_core::CourseStore;
use turna_media::{
    build_feedback_revision_prompt, export_course_preview_site, load_preview_feedback,
    load_preview_state, mark_feedback_handled, publish_preview_via_scp, save_preview_state,
    section_content_hash, start_local_preview_server, CoursePreviewStateFile,
    LocalPreviewServerHandle, PreviewFeedbackItem, SshCoursePublishResult, SshPreviewClient,
    SshPublishResult,
};

use crate::settings::AppSettings;
use crate::theme::{BRAND_TEAL, SUCCESS_GREEN, WARN_AMBER};

enum PreviewBgEvent {
    SectionPublished {
        section_id: String,
        result: Result<SshPublishResult, String>,
    },
    CoursePublished(Result<SshCoursePublishResult, String>),
    FeedbackPulled {
        section_id: String,
        result: Result<Vec<PreviewFeedbackItem>, String>,
    },
    ScpPublished(Result<String, String>),
    LocalServerStarted(Result<LocalPreviewServerHandle, String>),
    StaticSiteExported(Result<PathBuf, String>),
}

pub struct PreviewDialogState {
    pub open: bool,
    pub out_dir: String,
    pub ssh_rpc_target: String,
    pub scp_target: String,
    pub selected_section_id: String,
    pub local_port: u16,
    pub server: Option<LocalPreviewServerHandle>,
    pub preview_state: CoursePreviewStateFile,
    pub state_loaded_for: Option<PathBuf>,
    pub feedback_items: Vec<PreviewFeedbackItem>,
    pub selected_feedback_ids: BTreeSet<String>,
    pub extra_revision_note: String,
    pub busy: bool,
    pub status: Option<(bool, String)>,
    /// Cached `(store_revision, section_id, content_hash)` to avoid per-frame SHA-256 hashing.
    cached_section_hash: Option<(u64, String, String)>,
    busy_ops: usize,
    tx: mpsc::Sender<PreviewBgEvent>,
    rx: mpsc::Receiver<PreviewBgEvent>,
}

impl Default for PreviewDialogState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            open: false,
            out_dir: String::new(),
            ssh_rpc_target: "turna".to_string(),
            scp_target: "turna:/var/www/course-preview/".to_string(),
            selected_section_id: String::new(),
            local_port: 18420,
            server: None,
            preview_state: CoursePreviewStateFile::default(),
            state_loaded_for: None,
            feedback_items: Vec::new(),
            selected_feedback_ids: BTreeSet::new(),
            extra_revision_note: String::new(),
            busy: false,
            status: None,
            cached_section_hash: None,
            busy_ops: 0,
            tx,
            rx,
        }
    }
}

#[derive(Debug, Clone)]
pub enum PreviewDialogAction {
    None,
    RequestAiRevisionFromFeedback {
        section_id: String,
        prompt: String,
        feedback_ids: Vec<String>,
        expected_section_hash: String,
    },
}

impl PreviewDialogState {
    pub fn open_for_section(&mut self, store: &CourseStore, settings: &AppSettings, section_id: &str) {
        self.ensure_loaded(store, settings);
        if !section_id.trim().is_empty()
            && store.bundle.sections.iter().any(|s| s.id == section_id)
        {
            self.selected_section_id = section_id.to_string();
        }
        self.open = true;
    }

    pub fn stop_server(&mut self) {
        if let Some(mut srv) = self.server.take() {
            srv.stop();
        }
    }

    pub fn reset_for_course_switch(&mut self) {
        self.stop_server();
        self.busy_ops = 0;
        self.busy = false;
        // Replace the channel so in-flight workers from the previous course send into a
        // disconnected sender and their events can never mutate the new course.
        let (tx, rx) = mpsc::channel();
        self.tx = tx;
        self.rx = rx;
        self.state_loaded_for = None;
        self.preview_state = CoursePreviewStateFile::default();
        self.feedback_items.clear();
        self.selected_feedback_ids.clear();
        self.selected_section_id.clear();
        self.extra_revision_note.clear();
        self.out_dir.clear();
        self.status = None;
        self.cached_section_hash = None;
    }

    fn section_hash_cached(&mut self, store: &CourseStore, section_id: &str) -> Option<&str> {
        let rev = store.revision();
        let hit = self
            .cached_section_hash
            .as_ref()
            .is_some_and(|(r, sid, _)| *r == rev && sid == section_id);
        if !hit {
            let sec = store.bundle.sections.iter().find(|s| s.id == section_id)?;
            let hash = section_content_hash(sec);
            self.cached_section_hash = Some((rev, section_id.to_string(), hash));
        }
        self.cached_section_hash.as_ref().map(|(_, _, h)| h.as_str())
    }

    fn begin_bg_op(&mut self) -> mpsc::Sender<PreviewBgEvent> {
        self.busy_ops = self.busy_ops.saturating_add(1);
        self.busy = true;
        self.tx.clone()
    }

    pub fn ensure_loaded(&mut self, store: &CourseStore, settings: &AppSettings) {
        if let Some(dir) = &store.course_dir {
            if self.state_loaded_for.as_ref() != Some(dir) {
                self.preview_state = load_preview_state(dir);
                if !self.preview_state.ssh_target.trim().is_empty() {
                    self.ssh_rpc_target = self.preview_state.ssh_target.clone();
                } else if !settings.preview_ssh_target.trim().is_empty() {
                    self.ssh_rpc_target = settings.preview_ssh_target.clone();
                }
                self.feedback_items = load_preview_feedback(dir);
                self.state_loaded_for = Some(dir.clone());
            }
        }
        if self.selected_section_id.is_empty()
            || !store
                .bundle
                .sections
                .iter()
                .any(|s| s.id == self.selected_section_id)
        {
            self.selected_section_id = store
                .bundle
                .sections
                .first()
                .map(|s| s.id.clone())
                .unwrap_or_default();
        }
    }

    pub fn refresh_feedback(&mut self, store: &CourseStore) {
        if let Some(dir) = &store.course_dir {
            self.feedback_items = load_preview_feedback(dir);
        }
    }

    /// Record feedback IDs as pending resolution until the revised section is republished.
    pub fn mark_pending_feedback(
        &mut self,
        store: &CourseStore,
        section_id: &str,
        feedback_ids: &[String],
    ) {
        let entry = self
            .preview_state
            .sections
            .entry(section_id.to_string())
            .or_default();
        entry.record_pending_feedback(feedback_ids);
        if let Some(dir) = &store.course_dir {
            let _ = save_preview_state(dir, &self.preview_state);
        }
    }

    /// Called by `app.rs` ONLY AFTER an AI revision passes validation and is confirmed/applied
    /// to `store`: records feedback IDs as pending for `updated_section_id`, hot-updates the
    /// local preview server if running, auto-republishes via SSH RPC if this section has an
    /// existing remote `preview_id`, or settles local-only feedback cleanly.
    pub fn on_course_updated_after_ai_apply(
        &mut self,
        store: &CourseStore,
        updated_section_id: Option<&str>,
        applied_feedback_ids: &[String],
    ) {
        if let Some(srv) = &self.server {
            srv.update_bundle(store.bundle.clone());
        }
        let Some(sid) = updated_section_id.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        if !applied_feedback_ids.is_empty() {
            self.mark_pending_feedback(store, sid, applied_feedback_ids);
            for fid in applied_feedback_ids {
                self.selected_feedback_ids.remove(fid);
            }
        }
        let has_remote_preview = self
            .preview_state
            .sections
            .get(sid)
            .map(|st| !st.preview_id.is_empty() && !st.pending_feedback_ids.is_empty())
            .unwrap_or(false);
        if has_remote_preview {
            self.start_ssh_publish_section(store, sid);
        } else if !applied_feedback_ids.is_empty() {
            // Local-only preview feedback (not tied to a remote SSH preview_id):
            // settle locally now that the revised section is applied & local server hot-updated.
            let settled = if let Some(st) = self.preview_state.sections.get_mut(sid) {
                let ids = std::mem::take(&mut st.pending_feedback_ids);
                for id in &ids {
                    if !st.handled_feedback_ids.contains(id) {
                        st.handled_feedback_ids.push(id.clone());
                    }
                }
                ids
            } else {
                applied_feedback_ids.to_vec()
            };
            if let Some(dir) = &store.course_dir {
                let _ = save_preview_state(dir, &self.preview_state);
                let _ = mark_feedback_handled(dir, &settled);
                self.feedback_items = load_preview_feedback(dir);
            }
            self.status = Some((
                true,
                format!(
                    "已应用 AI 修订并热更新本地预览，已结案 {} 条本地反馈。",
                    settled.len()
                ),
            ));
        }
    }

    pub fn start_ssh_publish_section(&mut self, store: &CourseStore, section_id: &str) {
        self.start_ssh_publish_section_with_ctx(store, section_id, None);
    }

    fn start_ssh_publish_section_with_ctx(
        &mut self,
        store: &CourseStore,
        section_id: &str,
        ctx: Option<egui::Context>,
    ) {
        let Some(sec) = store.bundle.sections.iter().find(|s| s.id == section_id).cloned() else {
            self.status = Some((false, format!("未找到章节 {section_id}")));
            return;
        };
        let vocab = store.bundle.vocab.clone();
        let preview_id = self
            .preview_state
            .sections
            .get(section_id)
            .map(|s| s.preview_id.clone())
            .unwrap_or_default();
        let ssh_target = self.ssh_rpc_target.clone();
        let sid = section_id.to_string();
        let tx = self.begin_bg_op();
        self.status = Some((true, format!("正在通过 SSH ({ssh_target}) 发布章节 {sid}...")));
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let client = SshPreviewClient::new(ssh_target);
                client.publish_section(&sec, &vocab, &preview_id)
            }))
            .unwrap_or_else(|_| Err("章节发布后台任务发生内部错误".to_string()));
            let _ = tx.send(PreviewBgEvent::SectionPublished {
                section_id: sid,
                result,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub fn poll(&mut self, store: &CourseStore) {
        while let Ok(ev) = self.rx.try_recv() {
            self.busy_ops = self.busy_ops.saturating_sub(1);
            self.busy = self.busy_ops > 0;
            match ev {
                PreviewBgEvent::SectionPublished { section_id, result } => match result {
                    Ok(pub_res) => {
                        let st = self
                            .preview_state
                            .sections
                            .entry(section_id.clone())
                            .or_default();
                        let settled = st.settle_pending_after_publish(
                            pub_res.preview_id.clone(),
                            pub_res.url.clone(),
                            pub_res.revision,
                            pub_res.content_hash.clone(),
                        );
                        self.preview_state.ssh_target = self.ssh_rpc_target.clone();
                        if let Some(dir) = &store.course_dir {
                            let _ = save_preview_state(dir, &self.preview_state);
                            if !settled.is_empty() {
                                let _ = mark_feedback_handled(dir, &settled);
                                self.feedback_items = load_preview_feedback(dir);
                            }
                        }
                        let settled_note = if settled.is_empty() {
                            String::new()
                        } else {
                            format!("，已结案 {} 条待处理反馈", settled.len())
                        };
                        self.status = Some((
                            true,
                            format!(
                                "已发布章节 {section_id}（第 {} 版）：{}{settled_note}",
                                pub_res.revision, pub_res.url
                            ),
                        ));
                    }
                    Err(e) => {
                        self.status =
                            Some((false, format!("SSH 发布失败（待结案反馈保持未处理）：{e}")));
                    }
                },
                PreviewBgEvent::CoursePublished(result) => match result {
                    Ok(res) => {
                        self.preview_state.course_id = res.course_id.clone();
                        self.preview_state.course_url = res.url.clone();
                        self.preview_state.ssh_target = self.ssh_rpc_target.clone();
                        let mut settled_all = Vec::new();
                        for (sid, sres) in res.section_states {
                            let st = self.preview_state.sections.entry(sid).or_default();
                            let settled = st.settle_pending_after_publish(
                                sres.preview_id,
                                sres.url,
                                sres.revision,
                                sres.content_hash,
                            );
                            settled_all.extend(settled);
                        }
                        if let Some(dir) = &store.course_dir {
                            let _ = save_preview_state(dir, &self.preview_state);
                            if !settled_all.is_empty() {
                                let _ = mark_feedback_handled(dir, &settled_all);
                                self.feedback_items = load_preview_feedback(dir);
                            }
                        }
                        self.status = Some((true, format!("已发布整门课程预览：{}", res.url)));
                    }
                    Err(e) => self.status = Some((false, format!("发布整门课程失败：{e}"))),
                },
                PreviewBgEvent::FeedbackPulled { section_id, result } => match result {
                    Ok(remote_items) => {
                        let handled_set: BTreeSet<String> = self
                            .preview_state
                            .sections
                            .get(&section_id)
                            .map(|s| s.handled_feedback_ids.iter().cloned().collect())
                            .unwrap_or_default();
                        let mut merged = self.feedback_items.clone();
                        let mut added = 0usize;
                        for mut item in remote_items {
                            if handled_set.contains(&item.id) {
                                item.handled = true;
                            }
                            if let Some(existing) = merged.iter_mut().find(|m| m.id == item.id) {
                                existing.comment = item.comment;
                                existing.handled = existing.handled || item.handled;
                            } else {
                                merged.push(item);
                                added += 1;
                            }
                        }
                        self.feedback_items = merged;
                        if let Some(dir) = &store.course_dir {
                            let _ = turna_media::save_preview_feedback(dir, &self.feedback_items);
                        }
                        self.status = Some((true, format!("已从远程拉取反馈（新增 {added} 条）")));
                    }
                    Err(e) => self.status = Some((false, format!("拉取远程反馈失败：{e}"))),
                },
                PreviewBgEvent::ScpPublished(res) => match res {
                    Ok(msg) => self.status = Some((true, msg)),
                    Err(e) => self.status = Some((false, e)),
                },
                PreviewBgEvent::LocalServerStarted(res) => match res {
                    Ok(handle) => {
                        let url = handle.url.clone();
                        if let Some(mut old) = self.server.replace(handle) {
                            old.stop();
                        }
                        self.status = Some((true, format!("本地审校服务已启动：{url}")));
                    }
                    Err(e) => self.status = Some((false, e)),
                },
                PreviewBgEvent::StaticSiteExported(res) => match res {
                    Ok(idx) => {
                        self.status =
                            Some((true, format!("已生成静态预览站：{}", idx.display())));
                    }
                    Err(e) => self.status = Some((false, format!("生成失败: {e}"))),
                },
            }
        }
    }
}

pub fn show_preview_dialog(
    ctx: &egui::Context,
    state: &mut PreviewDialogState,
    store: &CourseStore,
    settings: &mut AppSettings,
    rt: &Runtime,
) -> PreviewDialogAction {
    state.poll(store);
    if state.busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if !state.open {
        return PreviewDialogAction::None;
    }
    state.ensure_loaded(store, settings);
    if state.out_dir.is_empty() {
        if let Some(dir) = &store.course_dir {
            state.out_dir = dir.join(".preview_site").display().to_string();
        }
    }

    let mut action = PreviewDialogAction::None;
    let mut open = state.open;
    let p = crate::theme::palette(ctx);
    crate::ui_kit::responsive_window("网页审校预览与反馈修订", ctx, [780.0, 620.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt("preview_dialog_outer_scroll")
                .show(ui, |ui| {
            // 1. Remote SSH Preview RPC
            crate::ui_kit::inset_panel(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("1. 远程 SSH 预览服务 (course_preview RPC)")
                            .strong()
                            .color(p.accent_text),
                    );
                    if state.busy {
                        ui.spinner();
                        ui.weak("SSH 同步中...");
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("SSH 别名:");
                    let ssh_resp = ui
                        .add(TextEdit::singleline(&mut state.ssh_rpc_target).desired_width(140.0));
                    if ssh_resp.changed() {
                        settings.preview_ssh_target = state.ssh_rpc_target.clone();
                    }
                    if ssh_resp.lost_focus() {
                        settings.save();
                    }
                    ui.label("目标章节:");
                    ComboBox::from_id_salt("preview_section_combo")
                        .selected_text(&state.selected_section_id)
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            for s in &store.bundle.sections {
                                ui.selectable_value(
                                    &mut state.selected_section_id,
                                    s.id.clone(),
                                    format!("{} ({})", s.name, s.id),
                                );
                            }
                        });
                });

                let selected_sid = state.selected_section_id.clone();
                let cur_sec_state = state.preview_state.sections.get(&selected_sid).cloned();
                if let Some(ref st) = cur_sec_state {
                    if !st.url.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label("章节链接:");
                            ui.hyperlink(&st.url);
                            if ui.small_button("📋 复制").clicked() {
                                ui.ctx().copy_text(st.url.clone());
                                state.status = Some((true, "已复制远程预览链接".to_string()));
                            }
                        });
                    }
                    let dirty_str = state
                        .section_hash_cached(store, &selected_sid)
                        .is_some_and(|h| h != st.published_hash);
                    let rev_msg = if st.published_revision == 0 {
                        "尚未发布到远程预览服务。".to_string()
                    } else if dirty_str {
                        format!(
                            "已发布第 {} 版；当前草稿有未发布修改（待结案反馈 {} 条）。",
                            st.published_revision,
                            st.pending_feedback_ids.len()
                        )
                    } else {
                        format!(
                            "当前草稿已发布为第 {} 版（待结案反馈 {} 条）。",
                            st.published_revision,
                            st.pending_feedback_ids.len()
                        )
                    };
                    ui.weak(rev_msg);
                }
                if !state.preview_state.course_url.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label("整课链接:");
                        ui.hyperlink(&state.preview_state.course_url);
                    });
                }

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !state.busy && !state.selected_section_id.is_empty(),
                            egui::Button::new("🚀 发布 / 更新当前章节"),
                        )
                        .clicked()
                    {
                        let sid = state.selected_section_id.clone();
                        state.start_ssh_publish_section_with_ctx(store, &sid, Some(ctx.clone()));
                    }
                    if ui
                        .add_enabled(!state.busy, egui::Button::new("📚 发布整门课程预览"))
                        .clicked()
                    {
                        if let Some(dir) = store.course_dir.clone() {
                            let bundle = store.bundle.clone();
                            let target = state.ssh_rpc_target.clone();
                            let cid = state.preview_state.course_id.clone();
                            let tx = state.begin_bg_op();
                            let ctx_c = ctx.clone();
                            state.status = Some((true, format!("正在发布整门课程至 {target}...")));
                            std::thread::spawn(move || {
                                let res = std::panic::catch_unwind(
                                    std::panic::AssertUnwindSafe(|| {
                                        let client = SshPreviewClient::new(target);
                                        client.publish_course(&bundle, &dir, &cid, "")
                                    }),
                                )
                                .unwrap_or_else(|_| {
                                    Err("整门课程发布后台任务发生内部错误".to_string())
                                });
                                let _ = tx.send(PreviewBgEvent::CoursePublished(res));
                                ctx_c.request_repaint();
                            });
                        }
                    }
                    let has_pid = cur_sec_state
                        .as_ref()
                        .map(|s| !s.preview_id.is_empty())
                        .unwrap_or(false);
                    if ui
                        .add_enabled(
                            !state.busy && has_pid,
                            egui::Button::new("⬇ 拉取远程反馈"),
                        )
                        .clicked()
                    {
                        if let Some(ref st) = cur_sec_state {
                            let pid = st.preview_id.clone();
                            let sid = state.selected_section_id.clone();
                            let target = state.ssh_rpc_target.clone();
                            let tx = state.begin_bg_op();
                            let ctx_c = ctx.clone();
                            std::thread::spawn(move || {
                                let res = std::panic::catch_unwind(
                                    std::panic::AssertUnwindSafe(|| {
                                        let client = SshPreviewClient::new(target);
                                        client.feedback(&pid, &sid)
                                    }),
                                )
                                .unwrap_or_else(|_| {
                                    Err("拉取远程反馈后台任务发生内部错误".to_string())
                                });
                                let _ = tx.send(PreviewBgEvent::FeedbackPulled {
                                    section_id: sid,
                                    result: res,
                                });
                                ctx_c.request_repaint();
                            });
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 2. Built-in local interactive HTTP preview server
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(
                    RichText::new("2. 本地审校预览服务（支持浏览器内逐题批注与热更新）")
                        .strong()
                        .color(BRAND_TEAL),
                );
                ui.horizontal(|ui| {
                    ui.label("端口:");
                    ui.add(egui::DragValue::new(&mut state.local_port).range(1024..=65535));
                    if state.server.is_none() {
                        if ui
                            .add_enabled(!state.busy, egui::Button::new("▶ 启动本地审校服务"))
                            .clicked()
                        {
                            if let Some(dir) = store.course_dir.clone() {
                                let bundle = store.bundle.clone();
                                let port = state.local_port;
                                let tx = state.begin_bg_op();
                                let ctx_c = ctx.clone();
                                state.status =
                                    Some((true, format!("正在启动本地审校服务 (端口 {port})...")));
                                rt.spawn(async move {
                                    let res = start_local_preview_server(bundle, dir, port).await;
                                    let _ = tx.send(PreviewBgEvent::LocalServerStarted(res));
                                    ctx_c.request_repaint();
                                });
                            }
                        }
                    } else {
                        if ui.button("⏹ 停止服务").clicked() {
                            if let Some(mut s) = state.server.take() {
                                s.stop();
                            }
                            state.status = Some((true, "已停止本地审校预览服务".to_string()));
                        }
                        if ui.button("🔄 同步最新草稿").clicked() {
                            if let Some(ref srv) = state.server {
                                srv.update_bundle(store.bundle.clone());
                                state.status = Some((true, "本地预览页已热更新至当前草稿".to_string()));
                            }
                        }
                        if let Some(ref srv) = state.server {
                            ui.hyperlink(&srv.url);
                            if ui.small_button("📋 复制链接").clicked() {
                                ui.ctx().copy_text(srv.url.clone());
                                state.status = Some((true, "已复制本地预览链接".to_string()));
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 3. Reviewer feedback list + safe AI revision trigger
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let pending_cnt = state.feedback_items.iter().filter(|f| !f.handled).count();
                    ui.label(
                        RichText::new(format!(
                            "3. 审校反馈留言（未处理 {pending_cnt} / 共 {}）",
                            state.feedback_items.len()
                        ))
                        .strong()
                        .color(BRAND_TEAL),
                    );
                    if ui.small_button("🔄 刷新本地反馈").clicked() {
                        state.refresh_feedback(store);
                    }
                    if ui
                        .add_enabled(
                            !state.selected_feedback_ids.is_empty(),
                            egui::Button::new("✓ 标记选中已处理"),
                        )
                        .clicked()
                    {
                        if let Some(dir) = &store.course_dir {
                            let ids: Vec<String> =
                                state.selected_feedback_ids.iter().cloned().collect();
                            if let Ok(n) = mark_feedback_handled(dir, &ids) {
                                state.status =
                                    Some((true, format!("已标记 {n} 条反馈为已处理")));
                                state.selected_feedback_ids.clear();
                                state.refresh_feedback(store);
                            }
                        }
                    }
                });

                if state.feedback_items.is_empty() {
                    ui.weak("暂无审校批注。可从远程拉取反馈，或启动本地服务后在浏览器点击「💬 批注」。");
                } else {
                    let total_fb = state.feedback_items.len();
                    ScrollArea::vertical()
                        .id_salt("preview_feedback_scroll")
                        .max_height(150.0)
                        .show_rows(ui, 24.0, total_fb, |ui, row_range| {
                            let start = row_range.start.min(total_fb);
                            let end = row_range.end.min(total_fb);
                            for idx in start..end {
                                let fb = &state.feedback_items[idx];
                                ui.push_id(idx, |ui| {
                                    ui.horizontal(|ui| {
                                        let mut checked =
                                            state.selected_feedback_ids.contains(&fb.id);
                                        if ui.checkbox(&mut checked, "").changed() {
                                            if checked {
                                                state.selected_feedback_ids.insert(fb.id.clone());
                                            } else {
                                                state.selected_feedback_ids.remove(&fb.id);
                                            }
                                        }
                                        if fb.handled {
                                            ui.colored_label(SUCCESS_GREEN, "[已处理]");
                                        } else {
                                            ui.colored_label(WARN_AMBER, "[待处理]");
                                        }
                                        ui.weak(format!("[{}]", fb.category));
                                        if !fb.location.trim().is_empty() {
                                            ui.monospace(&fb.location);
                                        } else {
                                            ui.monospace(format!(
                                                "{}/{}",
                                                fb.section_id, fb.lesson_id
                                            ));
                                        }
                                        ui.strong(&fb.author);
                                        ui.add(egui::Label::new(&fb.comment).truncate())
                                            .on_hover_text(&fb.comment);
                                    });
                                });
                            }
                        });
                }

                ui.horizontal_wrapped(|ui| {
                    ui.label("补充要求:");
                    let nw = crate::ui_kit::clamped_field_width(ui, 290.0, 140.0);
                    ui.add(
                        TextEdit::singleline(&mut state.extra_revision_note)
                            .hint_text("可选：补充给 AI 的修订说明...")
                            .desired_width(nw),
                    );
                    if ui
                        .add_enabled(
                            !state.selected_feedback_ids.is_empty(),
                            egui::Button::new("✨ 按选中反馈发起 AI 修订"),
                        )
                        .clicked()
                    {
                        let chosen: Vec<&PreviewFeedbackItem> = state
                            .feedback_items
                            .iter()
                            .filter(|f| state.selected_feedback_ids.contains(&f.id))
                            .collect();
                        let distinct_secs: BTreeSet<&str> =
                            chosen.iter().map(|f| f.section_id.as_str()).collect();
                        if distinct_secs.len() > 1 {
                            state.status = Some((
                                false,
                                format!(
                                    "选中反馈跨越了 {} 个章节（{}），请按单个章节分批修订。",
                                    distinct_secs.len(),
                                    distinct_secs.into_iter().collect::<Vec<_>>().join(", ")
                                ),
                            ));
                        } else if let Some(first) = chosen.first() {
                            let target_sec_id = first.section_id.clone();
                            if let Some(sec) = store
                                .bundle
                                .sections
                                .iter()
                                .find(|s| s.id == target_sec_id)
                            {
                                let prompt = build_feedback_revision_prompt(
                                    sec,
                                    &chosen,
                                    &state.extra_revision_note,
                                );
                                let fb_ids: Vec<String> =
                                    chosen.iter().map(|f| f.id.clone()).collect();
                                let expected_section_hash = state
                                    .section_hash_cached(store, &target_sec_id)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| section_content_hash(sec));
                                // NOTE: Do NOT call mark_pending_feedback yet — wait until AI revision
                                // passes validation and is confirmed/applied in Diff dialog!
                                action = PreviewDialogAction::RequestAiRevisionFromFeedback {
                                    section_id: target_sec_id,
                                    prompt,
                                    feedback_ids: fb_ids,
                                    expected_section_hash,
                                };
                            } else {
                                state.status = Some((
                                    false,
                                    format!("当前课程中不存在章节 {target_sec_id}"),
                                ));
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 4. Static HTML export & SCP publish
            crate::ui_kit::inset_panel(ui, |ui| {
                ui.label(
                    RichText::new("4. 静态 HTML 导出与 SCP 发布")
                        .strong()
                        .color(p.accent_text),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("本地目录:");
                    let ow = crate::ui_kit::clamped_field_width(ui, 340.0, 96.0);
                    ui.add(TextEdit::singleline(&mut state.out_dir).desired_width(ow));
                    if ui
                        .add_enabled(!state.busy, egui::Button::new("生成静态站"))
                        .clicked()
                    {
                        let bundle = store.bundle.clone();
                        let out_dir = PathBuf::from(&state.out_dir);
                        let tx = state.begin_bg_op();
                        let ctx_c = ctx.clone();
                        state.status = Some((true, "正在后台生成静态预览站...".to_string()));
                        rt.spawn_blocking(move || {
                            let res = std::panic::catch_unwind(
                                std::panic::AssertUnwindSafe(|| {
                                    export_course_preview_site(&bundle, out_dir)
                                        .map_err(|e| e.to_string())
                                }),
                            )
                            .unwrap_or_else(|_| {
                                Err("静态预览站生成后台任务发生内部错误".to_string())
                            });
                            let _ = tx.send(PreviewBgEvent::StaticSiteExported(res));
                            ctx_c.request_repaint();
                        });
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("SCP 目标:");
                    let sw = crate::ui_kit::clamped_field_width(ui, 340.0, 96.0);
                    ui.add(TextEdit::singleline(&mut state.scp_target).desired_width(sw));
                    if ui
                        .add_enabled(!state.busy, egui::Button::new("SCP 发布"))
                        .clicked()
                    {
                        let local = PathBuf::from(&state.out_dir);
                        let target = state.scp_target.clone();
                        let tx = state.begin_bg_op();
                        let ctx_c = ctx.clone();
                        std::thread::spawn(move || {
                            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                || publish_preview_via_scp(&local, &target),
                            ))
                            .unwrap_or_else(|_| {
                                Err("SCP 发布后台任务发生内部错误".to_string())
                            });
                            let _ = tx.send(PreviewBgEvent::ScpPublished(res));
                            ctx_c.request_repaint();
                        });
                    }
                });
            });

            if let Some((ok, msg)) = &state.status {
                ui.add_space(4.0);
                ui.colored_label(if *ok { p.success } else { p.danger }, msg);
            }
                });
        });

    if !open {
        state.stop_server();
        state.status = None;
    }
    state.open = open;
    action
}
