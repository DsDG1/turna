//! Right-side Copilot Dock (`Ctrl+J`) and floating PreviewHost confirmation strip.
//!
//! Mirrors `tool/gui/src/widgets/experience_dock.py` & `preview_host.py`.

use egui::{RichText, ScrollArea, TextEdit, Ui};
use turna_course_core::CourseStore;
use turna_experience::{
    compute_proactive_suggestions, route_user_intent, ContextBus, Priority, RoutedIntent,
    Suggestion, SuggestionAction,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};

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
        if self.suggestions.is_empty() {
            return;
        }
        self.selected_idx = if self.selected_idx == 0 {
            self.suggestions.len() - 1
        } else {
            self.selected_idx - 1
        };
    }

    pub fn select_next(&mut self) {
        if self.suggestions.is_empty() {
            return;
        }
        self.selected_idx = (self.selected_idx + 1) % self.suggestions.len();
    }
}

pub enum CopilotOutput {
    None,
    Routed(RoutedIntent),
}

/// Render the right-side Copilot Dock.
pub fn show_copilot_dock(
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut CopilotState,
) -> CopilotOutput {
    state.unread_count = 0;
    let mut output = CopilotOutput::None;

    ui.horizontal(|ui| {
        ui.label(RichText::new("🤖 Copilot 助手").strong().color(BRAND_TEAL));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("✕").on_hover_text("收起 (Ctrl+J)").clicked() {
                state.open = false;
            }
            if ui.small_button("🔄").on_hover_text("重新扫描建议").clicked() {
                state.refresh(store);
            }
        });
    });
    ui.separator();

    // Intent input bar
    ui.horizontal(|ui| {
        let resp = ui.add(
            TextEdit::singleline(&mut state.intent_input)
                .hint_text("输入指令（如：规范化 / 体检 / 工坊 / 课时名）...")
                .desired_width(ui.available_width() - 56.0),
        );
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.small_button("执行").clicked() || enter) && !state.intent_input.trim().is_empty() {
            let text = std::mem::take(&mut state.intent_input);
            let intent = route_user_intent(&text, store);
            state.bus.emit("intent", text);
            output = CopilotOutput::Routed(intent);
        }
    });

    if let Some(fb) = &state.last_feedback {
        ui.colored_label(SUCCESS_GREEN, RichText::new(fb).small());
    }
    ui.separator();

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("主动建议 ({} 条)", state.suggestions.len())).strong(),
        );
        ui.weak("[ / ] 切换");
    });

    let mut defer_id: Option<String> = None;
    let mut stage_preview: Option<Suggestion> = None;

    ScrollArea::vertical()
        .id_salt("copilot_suggestions_scroll")
        .show(ui, |ui| {
            if state.suggestions.is_empty() {
                ui.colored_label(SUCCESS_GREEN, "✓ 当前课程状态良好，暂无待处理建议。");
            } else {
                for (idx, sug) in state.suggestions.iter().enumerate() {
                    let is_sel = idx == state.selected_idx;
                    let pri_color = match sug.priority {
                        Priority::P0 => DANGER_RED,
                        Priority::P1 => WARN_AMBER,
                        Priority::P2 => BRAND_TEAL,
                        Priority::P3 => ui.visuals().text_color(),
                    };
                    egui::Frame::group(ui.style())
                        .stroke(if is_sel {
                            egui::Stroke::new(1.5_f32, BRAND_TEAL)
                        } else {
                            ui.visuals().widgets.noninteractive.bg_stroke
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    pri_color,
                                    RichText::new(format!("[{}]", sug.priority.label()))
                                        .small()
                                        .strong(),
                                );
                                if ui
                                    .selectable_label(is_sel, RichText::new(&sug.title).strong())
                                    .clicked()
                                {
                                    state.selected_idx = idx;
                                }
                            });
                            if !sug.why.is_empty() {
                                ui.label(RichText::new(&sug.why).small().weak());
                            }
                            ui.horizontal(|ui| {
                                if ui.small_button("👁 预览待应用").clicked() {
                                    stage_preview = Some(sug.clone());
                                }
                                if ui.small_button("暂缓").clicked() {
                                    defer_id = Some(sug.id.clone());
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
    if let Some(sug) = stage_preview {
        state.pending_preview = Some(sug);
    }

    output
}

/// Render the floating PreviewHost confirmation strip above the status bar when an action is staged.
pub fn show_preview_host_strip(ui: &mut Ui, state: &mut CopilotState) -> Option<SuggestionAction> {
    let preview = state.pending_preview.clone()?;
    let mut confirmed = None;

    egui::Frame::group(ui.style())
        .stroke(egui::Stroke::new(1.5_f32, BRAND_TEAL))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_TEAL, RichText::new("⚡ 待应用动作确认").strong());
                ui.label(&preview.preview_summary);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✕ 取消").clicked() {
                        state.pending_preview = None;
                    }
                    if ui.button("✅ 确认应用 (支持 Ctrl+Z)").clicked() {
                        confirmed = Some(preview.action.clone());
                        state.pending_preview = None;
                    }
                });
            });
        });

    confirmed
}
