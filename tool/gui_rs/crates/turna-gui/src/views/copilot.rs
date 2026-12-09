//! Right-side Copilot Dock (`Ctrl+J`), Ambient Banner, floating PreviewHost strip (Enter/Esc gate),
//! and Goal Sandbox Merge modal.
//!
//! Mirrors `tool/gui/src/widgets/{experience_dock.py, ambient_banner.py, preview_host.py, goal_merge_dialog.py}`.

use egui::{Key, RichText, ScrollArea, TextEdit, Ui};
use turna_course_core::CourseStore;
use turna_experience::{
    build_goal_plan, compute_proactive_suggestions, route_user_intent, run_goal_in_sandbox,
    ContextBus, GoalPlan, GoalSandboxPreview, Priority, RoutedIntent, Suggestion,
    SuggestionAction, SLASH_COMMANDS,
};

use crate::icons::Icon;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{
    icon_only_button, inset_panel, pill_badge, primary_button, secondary_button,
};

#[derive(Default)]
pub struct CopilotState {
    pub open: bool,
    pub bus: ContextBus,
    pub suggestions: Vec<Suggestion>,
    pub selected_idx: usize,
    pub unread_count: usize,
    pub intent_input: String,
    pub pending_preview: Option<Suggestion>,
    pub last_feedback: Option<String>,
    pub ambient_enabled: bool,

    // Goal sandbox modal
    pub goal_modal_open: bool,
    pub goal_plan: Option<GoalPlan>,
    pub goal_sandbox: Option<GoalSandboxPreview>,
}

impl CopilotState {
    pub fn refresh(&mut self, store: &CourseStore) {
        self.suggestions = compute_proactive_suggestions(store, &self.bus);
        if self.selected_idx >= self.suggestions.len() && !self.suggestions.is_empty() {
            self.selected_idx = self.suggestions.len() - 1;
        }
        if self.open {
            self.unread_count = 0;
        } else {
            self.unread_count = self.suggestions.len();
        }
    }

    pub fn select_prev(&mut self) {
        if !self.suggestions.is_empty() {
            self.selected_idx = if self.selected_idx == 0 {
                self.suggestions.len() - 1
            } else {
                self.selected_idx - 1
            };
        }
    }

    pub fn select_next(&mut self) {
        if !self.suggestions.is_empty() {
            self.selected_idx = (self.selected_idx + 1) % self.suggestions.len();
        }
    }

    pub fn open_goal_sandbox(&mut self, goal_text: &str, store: &CourseStore) {
        self.goal_plan = Some(build_goal_plan(goal_text, store));
        self.goal_sandbox = None;
        self.goal_modal_open = true;
    }
}

pub enum CopilotOutput {
    None,
    Close,
    Routed(RoutedIntent),
}

/// Non-modal Ambient Banner displayed at top of Editor when a P0/P1 suggestion exists.
pub fn show_ambient_banner(ui: &mut Ui, state: &mut CopilotState) {
    if !state.ambient_enabled || state.bus.is_muted() {
        return;
    }
    let Some(top) = state
        .suggestions
        .iter()
        .find(|s| matches!(s.priority, Priority::P0 | Priority::P1))
        .cloned()
    else {
        return;
    };
    let p = palette(ui.ctx());
    let (bg, col) = if top.priority == Priority::P0 {
        (p.danger_subtle, p.danger)
    } else {
        (p.warn_subtle, p.warn)
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, col))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                pill_badge(ui, &format!("{:?}", top.priority), col, egui::Color32::WHITE);
                ui.strong(&top.title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("静音 4h").clicked() {
                        state.bus.mute_for_hours(4);
                    }
                    if ui.small_button("暂缓").clicked() {
                        state.bus.defer_suggestion(&top.id);
                    }
                    if secondary_button(ui, Some(Icon::Eye), "预览待应用").clicked() {
                        state.pending_preview = Some(top);
                    }
                });
            });
        });
    ui.add_space(6.0);
}

pub fn show_copilot_dock(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut CopilotState,
) -> CopilotOutput {
    state.unread_count = 0;
    let mut output = CopilotOutput::None;

    let p = palette(ui.ctx());
    inset_panel(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(Icon::Bot.widget(18.0, p.accent_text));
            ui.heading("助手");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_only_button(ui, Icon::X, 15.0, false)
                    .on_hover_text("收起 (Ctrl+J)")
                    .clicked()
                {
                    state.open = false;
                    output = CopilotOutput::Close;
                }
                if icon_only_button(ui, Icon::RefreshCw, 15.0, false)
                    .on_hover_text("刷新建议")
                    .clicked()
                {
                    state.refresh(store);
                }
                if state.bus.is_muted() {
                    if ui.small_button("🔊").on_hover_text("取消静音").clicked() {
                        state.bus.unmute();
                        state.refresh(store);
                    }
                } else if ui.small_button("🔇").on_hover_text("静音建议 4 小时").clicked() {
                    state.bus.mute_for_hours(4);
                    state.refresh(store);
                }
            });
        });

        // Metrics + focus / pin bar
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!(
                "接受 {} · 暂缓 {} · 指令 {}",
                state.bus.metrics.suggestions_accepted,
                state.bus.metrics.suggestions_deferred,
                state.bus.metrics.commands_executed
            ));
            if let Some(ref pin) = state.bus.pinned_node {
                ui.colored_label(BRAND_TEAL, format!("📌 {pin}"));
            }
        });
        ui.add_space(4.0);

        // Command / natural-language intent input box
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let btn_clicked = ui.button("执行").clicked();
                let resp = ui.add(
                    TextEdit::singleline(&mut state.intent_input)
                        .hint_text("输入 /why /fix /edit /goal /campaign 或自然语言...")
                        .desired_width(f32::INFINITY),
                );
                let submit =
                    (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) || btn_clicked;
                if submit && !state.intent_input.trim().is_empty() {
                    let text = std::mem::take(&mut state.intent_input);
                    let routed = route_user_intent(&text, store);
                    state.bus.emit("intent", text);
                    state.bus.metrics.commands_executed += 1;
                    output = CopilotOutput::Routed(routed);
                }
            });
        });

        // Slash command autocomplete chips when typing `/`
        if state.intent_input.trim_start().starts_with('/') {
            let prefix = state.intent_input.trim().to_lowercase();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for (cmd, desc) in SLASH_COMMANDS
                    .iter()
                    .filter(|(c, _)| c.to_lowercase().starts_with(&prefix) || prefix == "/")
                    .take(8)
                {
                    if ui.small_button(*cmd).on_hover_text(*desc).clicked() {
                        let base = cmd.split_whitespace().next().unwrap_or(cmd);
                        let routed = route_user_intent(base, store);
                        state.intent_input.clear();
                        state.bus.emit("slash", base);
                        state.bus.metrics.commands_executed += 1;
                        output = CopilotOutput::Routed(routed);
                    }
                }
            });
        }

        if let Some(ref fb) = state.last_feedback {
            ui.add_space(4.0);
            ui.colored_label(p.accent_text, fb);
        }
    });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("主动建议 ({})", state.suggestions.len()))
                .strong()
                .color(p.accent_text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("重置暂缓").clicked() {
                state.bus.clear_deferred();
                state.refresh(store);
            }
            if ui.small_button("🎯 目标沙箱").clicked() {
                state.open_goal_sandbox("", store);
            }
        });
    });
    ui.add_space(4.0);

    let mut defer_id: Option<String> = None;
    let mut preview_sug: Option<Suggestion> = None;

    ScrollArea::vertical()
        .id_salt("copilot_suggestions_scroll")
        .max_height(320.0)
        .show(ui, |ui| {
            if state.bus.is_muted() {
                ui.weak("🔇 主动建议已静音，点击右上角 🔊 恢复。");
            } else if state.suggestions.is_empty() {
                ui.colored_label(SUCCESS_GREEN, "✨ 当前课程状态良好，暂无待处理建议！");
            } else {
                for (i, s) in state.suggestions.iter().enumerate() {
                    let is_sel = i == state.selected_idx;
                    let badge_color = match s.priority {
                        Priority::P0 => DANGER_RED,
                        Priority::P1 => WARN_AMBER,
                        Priority::P2 => BRAND_TEAL,
                        Priority::P3 => ui.visuals().weak_text_color(),
                    };
                    let frame = egui::Frame::new()
                        .fill(if is_sel { p.bg_elevated } else { p.bg_surface })
                        .stroke(egui::Stroke::new(
                            if is_sel { 1.5_f32 } else { 1.0_f32 },
                            if is_sel { p.accent } else { p.border_subtle },
                        ))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(10));
                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                badge_color,
                                RichText::new(format!("[{:?}]", s.priority)).strong(),
                            );
                            if ui
                                .add(egui::Label::new(RichText::new(&s.title).strong()).sense(egui::Sense::click()))
                                .clicked()
                            {
                                state.selected_idx = i;
                            }
                        });
                        ui.weak(&s.why);
                        ui.horizontal(|ui| {
                            if ui.small_button("👁 预览待应用").clicked() {
                                state.selected_idx = i;
                                preview_sug = Some(s.clone());
                            }
                            if ui.small_button("暂缓 30m").clicked() {
                                defer_id = Some(s.id.clone());
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            }
        });

    if let Some(id) = defer_id {
        state.bus.defer_suggestion(&id);
        state.refresh(store);
    }
    if let Some(sug) = preview_sug {
        state.pending_preview = Some(sug);
    }

    // Recent session timeline
    ui.add_space(8.0);
    inset_panel(ui, |ui| {
        egui::CollapsingHeader::new("🕒 最近会话时间线")
            .id_salt("copilot_timeline")
            .default_open(false)
            .show(ui, |ui| {
                let events = state.bus.recent_events(8);
                if events.is_empty() {
                    ui.weak("暂无事件记录");
                } else {
                    for ev in events {
                        ui.horizontal(|ui| {
                            ui.colored_label(p.accent_text, format!("[{}]", ev.kind));
                            ui.weak(&ev.detail);
                        });
                    }
                }
            });
    });

    output
}

/// Render the floating PreviewHost confirmation strip above the status bar with Enter/Esc gate.
/// Returns `Some(SuggestionAction)` when the user confirms applying the previewed change.
pub fn show_preview_host_strip(ui: &mut Ui, state: &mut CopilotState) -> Option<SuggestionAction> {
    let sug = state.pending_preview.clone()?;
    let mut confirmed = None;
    let mut dismiss = false;

    if !ui.ctx().wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            confirmed = Some(sug.action.clone());
            dismiss = true;
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            dismiss = true;
        }
    }

    egui::Frame::group(ui.style())
        .stroke(egui::Stroke::new(1.5_f32, BRAND_TEAL))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(BRAND_TEAL, RichText::new("👁 PreviewHost 待应用：").strong());
                ui.strong(&sug.title);
                ui.weak("—");
                ui.label(&sug.preview_summary);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("✕ 取消 (Esc)").clicked() {
                        dismiss = true;
                    }
                    if primary_button(ui, Some(Icon::Check), "确认应用 (Enter)").clicked() {
                        confirmed = Some(sug.action.clone());
                        dismiss = true;
                    }
                });
            });
        });

    if dismiss {
        state.pending_preview = None;
    }
    if confirmed.is_some() {
        state.bus.metrics.suggestions_accepted += 1;
    }
    confirmed
}

/// Goal Sandbox Planning & Checklist Merge modal (mirrors `goal_merge_dialog.py`).
pub fn show_goal_sandbox_dialog(
    ctx: &egui::Context,
    state: &mut CopilotState,
    store: &mut CourseStore,
) -> Option<String> {
    if !state.goal_modal_open {
        return None;
    }
    let mut applied_msg = None;
    let mut open = state.goal_modal_open;
    let mut close_after = false;

    egui::Window::new("🎯 Goal 目标规划与课程沙箱预演")
        .open(&mut open)
        .default_size([660.0, 480.0])
        .resizable(true)
        .show(ctx, |ui| {
            if let Some(ref mut plan) = state.goal_plan {
                ui.strong(format!("目标：{}", plan.goal_text));
                ui.separator();
                ui.label("勾选要在沙箱中预演执行的步骤：");
                ScrollArea::vertical()
                    .id_salt("goal_steps_scroll")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for step in &mut plan.steps {
                            ui.checkbox(&mut step.selected, &step.title);
                            ui.weak(format!("   {}", step.description));
                        }
                    });
                ui.add_space(6.0);
                if ui.button("🧪 在沙箱中预演并生成 Diff").clicked() {
                    let preview = run_goal_in_sandbox(store, plan);
                    state.goal_sandbox = Some(preview);
                }
            }

            if let Some(ref preview) = state.goal_sandbox {
                ui.separator();
                ui.colored_label(BRAND_TEAL, RichText::new(&preview.summary).strong());
                ScrollArea::vertical()
                    .id_salt("goal_sandbox_diff_scroll")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for e in preview.diff.entries.iter().take(40) {
                            ui.label(format!("[{}] {} — {}", e.category, e.label, e.detail));
                        }
                    });
                ui.add_space(6.0);
                if ui.button("✅ 确认合并沙箱结果至当前课程 (支持 Undo)").clicked() {
                    store.push_undo();
                    store.bundle = preview.candidate_bundle.clone();
                    applied_msg = Some(format!("已合并 Goal 沙箱结果：{}", preview.summary));
                    close_after = true;
                }
            }
        });

    if close_after {
        state.goal_modal_open = false;
        state.goal_sandbox = None;
    } else {
        state.goal_modal_open = open;
    }
    applied_msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{apply_theme, ThemeMode};

    #[test]
    fn copilot_dock_width_does_not_grow_across_frames() {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        apply_theme(&ctx, ThemeMode::Dark);
        let store = CourseStore::new();
        let mut state = CopilotState::default();
        state.open = true;

        let mut raw_input = egui::RawInput::default();
        raw_input.screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        ));

        let mut widths = Vec::new();
        for _ in 0..15 {
            let mut panel_w = 0.0_f32;
            let _ = ctx.run(raw_input.clone(), |ctx| {
                let resp = egui::SidePanel::right("copilot_dock_test")
                    .default_width(300.0)
                    .min_width(240.0)
                    .show(ctx, |ui| {
                        let _ = show_copilot_dock(ui, &store, &mut state);
                    });
                panel_w = resp.response.rect.width();
            });
            widths.push(panel_w);
        }

        let settled = widths[2];
        let final_w = *widths.last().unwrap();
        assert!(
            (final_w - settled).abs() < 1.0,
            "Copilot panel width drifted from {settled} to {final_w} across frames: {widths:?}"
        );
        assert!(
            final_w < 400.0,
            "Copilot panel expanded unexpectedly to {final_w}: {widths:?}"
        );
    }
}
