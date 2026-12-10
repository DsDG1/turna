//! Course Web Preview & Reviewer Feedback Dialog:
//! - Remote SSH Preview RPC publish (`publish` single section / `publish-course` whole course / `feedback` pull)
//! - Persistent `.preview_state.json` (preview_id, url, revision, hash, pending_feedback_ids, handled_feedback_ids)
//! - Built-in local HTTP interactive review server (chunk-safe POST + live bundle hot-update)
//! - Safe feedback-to-prompt builder with `item_key`, submitted snapshots, and prompt-injection guard
//! - Auto-republish after AI revision; marks feedback handled ONLY after republish succeeds
//! - Static HTML export & SCP publish
//!
//! Mirrors `tool/gui/src/widgets/course_preview_dialog.py`.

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
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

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
    rx: Option<mpsc::Receiver<PreviewBgEvent>>,
}

impl Default for PreviewDialogState {
    fn default() -> Self {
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
            rx: None,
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

    pub fn reset_for_course_switch(&mut self) {
        if let Some(mut srv) = self.server.take() {
            srv.stop();
        }
        self.state_loaded_for = None;
        self.preview_state = CoursePreviewStateFile::default();
        self.feedback_items.clear();
        self.selected_feedback_ids.clear();
        self.selected_section_id.clear();
        self.out_dir.clear();
        self.status = None;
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
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.status = Some((true, format!("正在通过 SSH ({ssh_target}) 发布章节 {sid}...")));
        std::thread::spawn(move || {
            let client = SshPreviewClient::new(ssh_target);
            let result = client.publish_section(&sec, &vocab, &preview_id);
            let _ = tx.send(PreviewBgEvent::SectionPublished {
                section_id: sid,
                result,
            });
        });
    }

    pub fn poll(&mut self, store: &CourseStore) {
        let mut clear = false;
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                self.busy = false;
                clear = true;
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
                            self.status = Some((false, format!("SSH 发布失败（待结案反馈保持未处理）：{e}")));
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
                            self.status = Some((
                                true,
                                format!("已从远程拉取反馈（新增 {added} 条）"),
                            ));
                        }
                        Err(e) => self.status = Some((false, format!("拉取远程反馈失败：{e}"))),
                    },
                    PreviewBgEvent::ScpPublished(res) => match res {
                        Ok(msg) => self.status = Some((true, msg)),
                        Err(e) => self.status = Some((false, e)),
                    },
                }
            }
        }
        if clear {
            self.rx = None;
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
        ctx.request_repaint();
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
    egui::Window::new("🌐 网页审校预览与反馈修订")
        .open(&mut open)
        .default_size([780.0, 620.0])
        .resizable(true)
        .show(ctx, |ui| {
            // 1. Remote SSH Preview RPC
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("1. 远程 SSH 预览服务 (course_preview RPC)")
                            .strong()
                            .color(BRAND_TEAL),
                    );
                    if state.busy {
                        ui.spinner();
                        ui.weak("SSH 同步中...");
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("SSH 别名:");
                    if ui
                        .add(TextEdit::singleline(&mut state.ssh_rpc_target).desired_width(140.0))
                        .changed()
                    {
                        settings.preview_ssh_target = state.ssh_rpc_target.clone();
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

                let cur_sec = store
                    .bundle
                    .sections
                    .iter()
                    .find(|s| s.id == state.selected_section_id);
                let cur_sec_state = state
                    .preview_state
                    .sections
                    .get(&state.selected_section_id)
                    .cloned();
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
                    let dirty_str = cur_sec
                        .map(|s| section_content_hash(s) != st.published_hash)
                        .unwrap_or(false);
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
                        state.start_ssh_publish_section(store, &sid);
                    }
                    if ui
                        .add_enabled(!state.busy, egui::Button::new("📚 发布整门课程预览"))
                        .clicked()
                    {
                        if let Some(dir) = store.course_dir.clone() {
                            let bundle = store.bundle.clone();
                            let target = state.ssh_rpc_target.clone();
                            let cid = state.preview_state.course_id.clone();
                            let (tx, rx) = mpsc::channel();
                            state.rx = Some(rx);
                            state.busy = true;
                            state.status = Some((true, format!("正在发布整门课程至 {target}...")));
                            std::thread::spawn(move || {
                                let client = SshPreviewClient::new(target);
                                let res = client.publish_course(&bundle, &dir, &cid, "");
                                let _ = tx.send(PreviewBgEvent::CoursePublished(res));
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
                            let (tx, rx) = mpsc::channel();
                            state.rx = Some(rx);
                            state.busy = true;
                            std::thread::spawn(move || {
                                let client = SshPreviewClient::new(target);
                                let res = client.feedback(&pid, &sid);
                                let _ = tx.send(PreviewBgEvent::FeedbackPulled {
                                    section_id: sid,
                                    result: res,
                                });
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
                        if ui.button("▶ 启动本地审校服务").clicked() {
                            if let Some(dir) = store.course_dir.clone() {
                                let bundle = store.bundle.clone();
                                let port = state.local_port;
                                match rt.block_on(start_local_preview_server(bundle, dir, port)) {
                                    Ok(handle) => {
                                        let url = handle.url.clone();
                                        state.server = Some(handle);
                                        state.status =
                                            Some((true, format!("本地审校服务已启动：{url}")));
                                    }
                                    Err(e) => state.status = Some((false, e)),
                                }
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
                    ScrollArea::vertical()
                        .id_salt("preview_feedback_scroll")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for fb in &state.feedback_items {
                                ui.horizontal_wrapped(|ui| {
                                    let mut checked = state.selected_feedback_ids.contains(&fb.id);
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
                                        ui.monospace(format!("{}/{}", fb.section_id, fb.lesson_id));
                                    }
                                    ui.strong(&fb.author);
                                    ui.label(&fb.comment);
                                });
                            }
                        });
                }

                ui.horizontal(|ui| {
                    ui.label("补充要求:");
                    ui.add(
                        TextEdit::singleline(&mut state.extra_revision_note)
                            .hint_text("可选：补充给 AI 的修订说明...")
                            .desired_width(290.0),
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
                            if let Some(sec) = store
                                .bundle
                                .sections
                                .iter()
                                .find(|s| s.id == first.section_id)
                            {
                                let prompt = build_feedback_revision_prompt(
                                    sec,
                                    &chosen,
                                    &state.extra_revision_note,
                                );
                                let target_sec_id = first.section_id.clone();
                                let fb_ids: Vec<String> =
                                    chosen.iter().map(|f| f.id.clone()).collect();
                                let expected_section_hash = section_content_hash(sec);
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
                                    format!("当前课程中不存在章节 {}", first.section_id),
                                ));
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);

            // 4. Static HTML export & SCP publish
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(
                    RichText::new("4. 静态 HTML 导出与 SCP 发布")
                        .strong()
                        .color(BRAND_TEAL),
                );
                ui.horizontal(|ui| {
                    ui.label("本地目录:");
                    ui.add(TextEdit::singleline(&mut state.out_dir).desired_width(340.0));
                    if ui.button("生成静态站").clicked() {
                        match export_course_preview_site(
                            &store.bundle,
                            PathBuf::from(&state.out_dir),
                        ) {
                            Ok(idx) => {
                                state.status = Some((
                                    true,
                                    format!("已生成静态预览站：{}", idx.display()),
                                ));
                            }
                            Err(e) => state.status = Some((false, format!("生成失败: {e}"))),
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("SCP 目标:");
                    ui.add(TextEdit::singleline(&mut state.scp_target).desired_width(340.0));
                    if ui
                        .add_enabled(!state.busy, egui::Button::new("🚀 SCP 发布"))
                        .clicked()
                    {
                        let local = PathBuf::from(&state.out_dir);
                        let target = state.scp_target.clone();
                        let (tx, rx) = mpsc::channel();
                        state.rx = Some(rx);
                        state.busy = true;
                        std::thread::spawn(move || {
                            let res = publish_preview_via_scp(&local, &target);
                            let _ = tx.send(PreviewBgEvent::ScpPublished(res));
                        });
                    }
                });
            });

            if let Some((ok, msg)) = &state.status {
                ui.add_space(4.0);
                ui.colored_label(if *ok { SUCCESS_GREEN } else { DANGER_RED }, msg);
            }
        });

    state.open = open;
    action
}
