//! New Lesson Dialog & 3-Step Functional Lesson Wizard.
//!
//! Mirrors `tool/gui/src/dialogs/new_lesson_dialog.py` & `functional_lesson_wizard.py`.

use egui::{ComboBox, RichText, ScrollArea, TextEdit};
use serde_json::json;
use turna_course_core::{
    build_preset_lesson, default_guide_page, CourseBundle, CourseStore, InteractionType,
    TemplateType, LESSON_PRESETS,
};

use crate::theme::BRAND_TEAL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewLessonMode {
    Quick,
    Wizard,
}

pub struct NewLessonDialogState {
    pub open: bool,
    pub mode: NewLessonMode,
    pub section_id: String,
    pub unit_id: String,
    pub name: String,
    pub template: TemplateType,
    pub preset_id: String,
    pub generate_with_ai: bool,

    // 3-step FunctionalLessonWizard state
    pub wizard_step: usize, // 0, 1, 2
    pub stage_count: usize,
    pub items_per_stage: usize,
    pub listening_phase_count: usize,
    pub reading_paragraph_count: usize,
    pub guide_page_count: usize,
    pub primary_interaction: InteractionType,
}

impl Default for NewLessonDialogState {
    fn default() -> Self {
        Self {
            open: false,
            mode: NewLessonMode::Quick,
            section_id: String::new(),
            unit_id: String::new(),
            name: String::new(),
            template: TemplateType::Intro,
            preset_id: String::new(),
            generate_with_ai: false,
            wizard_step: 0,
            stage_count: 2,
            items_per_stage: 3,
            listening_phase_count: 3,
            reading_paragraph_count: 2,
            guide_page_count: 3,
            primary_interaction: InteractionType::MultipleChoice,
        }
    }
}

pub enum NewLessonOutcome {
    None,
    Created {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        trigger_ai: bool,
    },
}

impl NewLessonDialogState {
    pub fn open_for(&mut self, section_id: String, unit_id: String, wizard: bool) {
        self.section_id = section_id;
        self.unit_id = unit_id;
        self.mode = if wizard {
            NewLessonMode::Wizard
        } else {
            NewLessonMode::Quick
        };
        self.wizard_step = 0;
        self.name = format!("新{}", self.template.label());
        self.preset_id.clear();
        self.generate_with_ai = false;
        self.open = true;
    }

    fn build_wizard_content(&self) -> serde_json::Value {
        if !self.preset_id.is_empty() {
            if let Some(l) = build_preset_lesson(&self.preset_id, Some(&self.name)) {
                return serde_json::Value::Object(l.content);
            }
        }
        match self.template {
            TemplateType::Listening => {
                let canonical_types = ["wordPairing", "dialogue", "summary"];
                let mut phases = Vec::new();
                for i in 0..self.listening_phase_count.max(1) {
                    let ptype = canonical_types[i.min(canonical_types.len() - 1)];
                    let mut items = Vec::new();
                    for _ in 0..self.items_per_stage.max(1) {
                        items.push(InteractionType::ListenAndPick.default_item_json());
                    }
                    phases.push(json!({
                        "id": CourseBundle::next_short_id("lp"),
                        "name": format!("听力阶段 {}", i + 1),
                        "type": ptype,
                        "audioAsset": "",
                        "transcript": "",
                        "items": items
                    }));
                }
                json!({ "listeningPhases": phases })
            }
            TemplateType::Reading => {
                let paragraphs: Vec<serde_json::Value> = (0..self.reading_paragraph_count.max(1))
                    .map(|i| json!(format!("第 {} 段阅读正文...", i + 1)))
                    .collect();
                let mut items = Vec::new();
                for _ in 0..self.items_per_stage.max(1) {
                    items.push(InteractionType::ReadingMcq.default_item_json());
                }
                json!({
                    "readingPassage": {
                        "title": self.name,
                        "difficulty": 1,
                        "paragraphs": paragraphs
                    },
                    "stages": [{
                        "id": CourseBundle::next_short_id("st"),
                        "name": "阅读理解",
                        "items": items
                    }]
                })
            }
            TemplateType::Guide => {
                let pages: Vec<serde_json::Value> = (0..self.guide_page_count.max(1))
                    .map(|i| default_guide_page(&format!("第 {} 页", i + 1)))
                    .collect();
                json!({ "pages": pages })
            }
            TemplateType::Mastery => {
                // Mastery is canonically single-stage
                let mut items = Vec::new();
                for _ in 0..self.items_per_stage.max(3) {
                    items.push(self.primary_interaction.default_item_json());
                }
                json!({
                    "stages": [{
                        "id": CourseBundle::next_short_id("st"),
                        "name": "精通测评",
                        "items": items
                    }]
                })
            }
            TemplateType::Dialogue => {
                json!({
                    "dialogueScene": {
                        "id": CourseBundle::next_short_id("scene"),
                        "title": self.name,
                        "characters": [
                            { "id": "ayse", "name": "Ayşe" },
                            { "id": "ali", "name": "Ali" }
                        ],
                        "turns": [
                            { "id": CourseBundle::next_short_id("turn"), "speakerId": "ayse", "text": "Merhaba!" },
                            { "id": CourseBundle::next_short_id("turn"), "speakerId": "ali", "text": "Merhaba, nasılsın?" }
                        ]
                    },
                    "stages": [{
                        "id": CourseBundle::next_short_id("st"),
                        "name": "对话练习",
                        "items": [self.primary_interaction.default_item_json()]
                    }]
                })
            }
            _ => {
                let mut stages = Vec::new();
                for i in 0..self.stage_count.max(1) {
                    let mut items = Vec::new();
                    for _ in 0..self.items_per_stage.max(1) {
                        items.push(self.primary_interaction.default_item_json());
                    }
                    stages.push(json!({
                        "id": CourseBundle::next_short_id("st"),
                        "name": format!("阶段 {}", i + 1),
                        "items": items
                    }));
                }
                json!({ "stages": stages })
            }
        }
    }
}

pub fn show_new_lesson_dialog(
    ctx: &egui::Context,
    store: &mut CourseStore,
    state: &mut NewLessonDialogState,
) -> NewLessonOutcome {
    if !state.open {
        return NewLessonOutcome::None;
    }
    let mut outcome = NewLessonOutcome::None;
    let mut open = state.open;
    let mut close_clicked = false;

    egui::Window::new("🪄 新建课时 / 功能课向导")
        .open(&mut open)
        .default_size([560.0, 420.0])
        .resizable(true)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut state.mode, NewLessonMode::Quick, "快速新建");
                ui.selectable_value(&mut state.mode, NewLessonMode::Wizard, "🪄 功能课三步向导");
            });
            ui.separator();

            match state.mode {
                NewLessonMode::Quick => {
                    egui::Grid::new("quick_new_lesson_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("课时名称:");
                            ui.add(TextEdit::singleline(&mut state.name).desired_width(320.0));
                            ui.end_row();

                            ui.label("课型模板:");
                            ComboBox::from_id_salt("quick_new_tpl")
                                .selected_text(format!(
                                    "{} ({})",
                                    state.template.label(),
                                    state.template.as_str()
                                ))
                                .show_ui(ui, |ui| {
                                    for tpl in TemplateType::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut state.template,
                                                *tpl,
                                                format!("{} ({})", tpl.label(), tpl.as_str()),
                                            )
                                            .clicked()
                                            && state.name.starts_with('新')
                                        {
                                            state.name = format!("新{}", tpl.label());
                                        }
                                    }
                                });
                            ui.end_row();

                            ui.label("预设骨架:");
                            let preset_label = LESSON_PRESETS
                                .iter()
                                .find(|p| p.id == state.preset_id)
                                .map(|p| p.label)
                                .unwrap_or("（空白默认骨架）");
                            ComboBox::from_id_salt("quick_new_preset")
                                .selected_text(preset_label)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut state.preset_id,
                                        String::new(),
                                        "（空白默认骨架）",
                                    );
                                    for p in LESSON_PRESETS {
                                        ui.selectable_value(
                                            &mut state.preset_id,
                                            p.id.to_string(),
                                            format!("{} — {}", p.label, p.description),
                                        );
                                    }
                                });
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut state.generate_with_ai,
                        "✨ 创建后立即打开 AI 节点编辑生成内容",
                    );

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("✅ 创建课时").clicked() {
                            let name = if state.name.trim().is_empty() {
                                format!("新{}", state.template.label())
                            } else {
                                state.name.trim().to_string()
                            };
                            let created = if !state.preset_id.is_empty() {
                                store.add_lesson_from_preset(
                                    &state.section_id,
                                    &state.unit_id,
                                    &state.preset_id,
                                    Some(&name),
                                )
                            } else {
                                store.add_lesson(&state.section_id, &state.unit_id, name, state.template)
                            };
                            if let Some(lid) = created {
                                outcome = NewLessonOutcome::Created {
                                    section_id: state.section_id.clone(),
                                    unit_id: state.unit_id.clone(),
                                    lesson_id: lid,
                                    trigger_ai: state.generate_with_ai,
                                };
                            }
                        }
                        if ui.button("取消").clicked() {
                            close_clicked = true;
                        }
                    });
                }
                NewLessonMode::Wizard => {
                    ui.horizontal(|ui| {
                        let steps = ["1. 选课型与预设", "2. 配置阶段与题型配比", "3. 蓝图预览并创建"];
                        for (idx, s) in steps.iter().enumerate() {
                            let text = if idx == state.wizard_step {
                                RichText::new(*s).strong().color(BRAND_TEAL)
                            } else {
                                RichText::new(*s).weak()
                            };
                            if ui.selectable_label(idx == state.wizard_step, text).clicked() {
                                state.wizard_step = idx;
                            }
                        }
                    });
                    ui.separator();

                    match state.wizard_step {
                        0 => {
                            ui.horizontal(|ui| {
                                ui.label("课时名称:");
                                ui.add(TextEdit::singleline(&mut state.name).desired_width(300.0));
                            });
                            ui.add_space(6.0);
                            ui.label(RichText::new("选择课型:").strong());
                            ui.horizontal_wrapped(|ui| {
                                for tpl in TemplateType::ALL {
                                    if ui
                                        .selectable_label(state.template == *tpl, tpl.label())
                                        .clicked()
                                    {
                                        state.template = *tpl;
                                        if state.name.starts_with('新') {
                                            state.name = format!("新{}", tpl.label());
                                        }
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new("可选：套用标准预设").strong());
                            ComboBox::from_id_salt("wizard_preset_combo")
                                .selected_text(
                                    LESSON_PRESETS
                                        .iter()
                                        .find(|p| p.id == state.preset_id)
                                        .map(|p| p.label)
                                        .unwrap_or("（按第 2 步自定义结构）"),
                                )
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut state.preset_id,
                                        String::new(),
                                        "（按第 2 步自定义结构）",
                                    );
                                    for p in LESSON_PRESETS {
                                        ui.selectable_value(
                                            &mut state.preset_id,
                                            p.id.to_string(),
                                            format!("{} — {}", p.label, p.description),
                                        );
                                    }
                                });
                        }
                        1 => {
                            egui::Grid::new("wizard_step2_grid")
                                .num_columns(2)
                                .spacing([12.0, 8.0])
                                .show(ui, |ui| {
                                    match state.template {
                                        TemplateType::Listening => {
                                            ui.label("听力阶段数:");
                                            ui.add(egui::DragValue::new(&mut state.listening_phase_count).range(1..=6));
                                            ui.end_row();
                                            ui.label("每阶段题数:");
                                            ui.add(egui::DragValue::new(&mut state.items_per_stage).range(1..=10));
                                            ui.end_row();
                                        }
                                        TemplateType::Reading => {
                                            ui.label("阅读段落数:");
                                            ui.add(egui::DragValue::new(&mut state.reading_paragraph_count).range(1..=8));
                                            ui.end_row();
                                            ui.label("理解题数:");
                                            ui.add(egui::DragValue::new(&mut state.items_per_stage).range(1..=10));
                                            ui.end_row();
                                        }
                                        TemplateType::Guide => {
                                            ui.label("导览分页数:");
                                            ui.add(egui::DragValue::new(&mut state.guide_page_count).range(1..=10));
                                            ui.end_row();
                                        }
                                        _ => {
                                            ui.label("阶段数 (stages):");
                                            ui.add(egui::DragValue::new(&mut state.stage_count).range(1..=6));
                                            ui.end_row();
                                            ui.label("每阶段题数:");
                                            ui.add(egui::DragValue::new(&mut state.items_per_stage).range(1..=10));
                                            ui.end_row();
                                        }
                                    }
                                    ui.label("主互动题型:");
                                    ComboBox::from_id_salt("wizard_primary_it")
                                        .selected_text(state.primary_interaction.label())
                                        .show_ui(ui, |ui| {
                                            for it in InteractionType::ALL {
                                                ui.selectable_value(
                                                    &mut state.primary_interaction,
                                                    *it,
                                                    format!("{} ({})", it.label(), it.as_str()),
                                                );
                                            }
                                        });
                                    ui.end_row();
                                });
                            ui.add_space(6.0);
                            ui.checkbox(&mut state.generate_with_ai, "✨ 创建后使用 AI 自动填充内容");
                        }
                        _ => {
                            let preview = state.build_wizard_content();
                            ui.label(RichText::new("即将生成的课时骨架预览 (JSON):").strong());
                            ScrollArea::vertical()
                                .id_salt("wizard_preview_scroll")
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    ui.monospace(
                                        serde_json::to_string_pretty(&preview).unwrap_or_default(),
                                    );
                                });
                        }
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if state.wizard_step > 0 && ui.button("⬅ 上一步").clicked() {
                            state.wizard_step -= 1;
                        }
                        if state.wizard_step < 2 {
                            if ui.button("下一步 ➡").clicked() {
                                state.wizard_step += 1;
                            }
                        } else if ui.button("✅ 完成并创建课时").clicked() {
                            let name = if state.name.trim().is_empty() {
                                format!("新{}", state.template.label())
                            } else {
                                state.name.trim().to_string()
                            };
                            let content = state.build_wizard_content();
                            if let Some(lid) = store.add_lesson_with_content(
                                &state.section_id,
                                &state.unit_id,
                                name,
                                state.template,
                                content,
                            ) {
                                outcome = NewLessonOutcome::Created {
                                    section_id: state.section_id.clone(),
                                    unit_id: state.unit_id.clone(),
                                    lesson_id: lid,
                                    trigger_ai: state.generate_with_ai,
                                };
                            }
                        }
                        if ui.button("取消").clicked() {
                            close_clicked = true;
                        }
                    });
                }
            }
        });

    if matches!(outcome, NewLessonOutcome::Created { .. }) || close_clicked {
        state.open = false;
    } else {
        state.open = open;
    }
    outcome
}
