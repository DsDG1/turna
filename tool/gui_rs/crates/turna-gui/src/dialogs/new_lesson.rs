//! New Lesson Dialog & 3-Step Functional Lesson Wizard.
//!
//! Mirrors `retired-python-gui/src/dialogs/new_lesson_dialog.py` & `functional_lesson_wizard.py`.

use egui::{ComboBox, RichText, ScrollArea, TextEdit};
use serde_json::json;
use turna_course_core::{
    build_preset_lesson_with_vocab, default_guide_page, CourseBundle, CourseStore, InteractionType,
    TemplateType, LESSON_PRESETS,
};

use crate::theme::BRAND_TEAL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewLessonMode {
    Quick,
    Wizard,
}

#[derive(PartialEq, Eq)]
struct WizardPreviewKey {
    preset_id: String,
    template: TemplateType,
    name: String,
    stage_count: usize,
    items_per_stage: usize,
    listening_phase_count: usize,
    reading_paragraph_count: usize,
    reading_difficulty: u8,
    guide_page_count: usize,
    primary_interaction: InteractionType,
    mastery_mix: Vec<InteractionType>,
    first_vocab: Option<(String, String, String)>,
}

impl WizardPreviewKey {
    fn matches(&self, state: &NewLessonDialogState, store: &CourseStore) -> bool {
        let first_ok = match (&self.first_vocab, store.bundle.vocab.first()) {
            (Some((id, term, tr)), Some(v)) => {
                id == &v.id && term == &v.term && tr == &v.translation
            }
            (None, None) => true,
            _ => false,
        };
        first_ok
            && self.preset_id == state.preset_id
            && self.template == state.template
            && self.name == state.name
            && self.stage_count == state.stage_count
            && self.items_per_stage == state.items_per_stage
            && self.listening_phase_count == state.listening_phase_count
            && self.reading_paragraph_count == state.reading_paragraph_count
            && self.reading_difficulty == state.reading_difficulty
            && self.guide_page_count == state.guide_page_count
            && self.primary_interaction == state.primary_interaction
            && self.mastery_mix == state.mastery_mix
    }

    fn from_state(state: &NewLessonDialogState, store: &CourseStore) -> Self {
        Self {
            preset_id: state.preset_id.clone(),
            template: state.template,
            name: state.name.clone(),
            stage_count: state.stage_count,
            items_per_stage: state.items_per_stage,
            listening_phase_count: state.listening_phase_count,
            reading_paragraph_count: state.reading_paragraph_count,
            reading_difficulty: state.reading_difficulty,
            guide_page_count: state.guide_page_count,
            primary_interaction: state.primary_interaction,
            mastery_mix: state.mastery_mix.clone(),
            first_vocab: store
                .bundle
                .vocab
                .first()
                .map(|v| (v.id.clone(), v.term.clone(), v.translation.clone())),
        }
    }
}

struct CachedWizardPreview {
    key: WizardPreviewKey,
    value: serde_json::Value,
    pretty_json: Option<String>,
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
    pub reading_difficulty: u8,
    pub guide_page_count: usize,
    pub primary_interaction: InteractionType,
    pub mastery_mix: Vec<InteractionType>,
    pub show_raw_preview_json: bool,
    cached_preview: Option<CachedWizardPreview>,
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
            stage_count: 1,
            items_per_stage: 4,
            listening_phase_count: 3,
            reading_paragraph_count: 2,
            reading_difficulty: 1,
            guide_page_count: 2,
            primary_interaction: InteractionType::MultipleChoice,
            mastery_mix: vec![
                InteractionType::MultipleChoice,
                InteractionType::FillBlank,
                InteractionType::TranslateSentence,
                InteractionType::ReorderSentence,
            ],
            show_raw_preview_json: false,
            cached_preview: None,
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
        self.cached_preview = None;
        self.open = true;
    }

    fn effective_template(&self) -> TemplateType {
        if !self.preset_id.is_empty() {
            if let Some(p) = LESSON_PRESETS.iter().find(|p| p.id == self.preset_id) {
                return p.template;
            }
        }
        self.template
    }

    fn build_wizard_content(&self, store: &CourseStore) -> serde_json::Value {
        if !self.preset_id.is_empty() {
            let first_word = store
                .bundle
                .vocab
                .first()
                .map(|v| (v.id.as_str(), v.term.as_str(), v.translation.as_str()));
            if let Some(l) =
                build_preset_lesson_with_vocab(&self.preset_id, Some(&self.name), first_word)
            {
                return serde_json::Value::Object(l.content);
            }
        }
        match self.template {
            TemplateType::Listening => {
                let canonical_types = ["wordPairing", "dialogue", "summary"];
                let phase_names = ["听前词汇配对", "核心对话理解", "总结复听"];
                let mut phases = Vec::new();
                for i in 0..self.listening_phase_count.max(1) {
                    let ptype = canonical_types[i.min(canonical_types.len() - 1)];
                    let pname = phase_names
                        .get(i)
                        .copied()
                        .unwrap_or("听力阶段");
                    if ptype == "summary" {
                        // Canonical schema forbids `items` on `summary` phases (`listening_phase_has_items`).
                        phases.push(json!({
                            "id": CourseBundle::next_short_id("lp"),
                            "name": pname,
                            "type": "summary",
                            "audioAsset": "",
                            "transcript": ""
                        }));
                    } else {
                        let mut items = Vec::new();
                        for _ in 0..self.items_per_stage.max(1) {
                            items.push(InteractionType::ListenAndPick.default_item_json());
                        }
                        phases.push(json!({
                            "id": CourseBundle::next_short_id("lp"),
                            "name": pname,
                            "type": ptype,
                            "audioAsset": "",
                            "transcript": "",
                            "items": items
                        }));
                    }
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
                        "difficulty": self.reading_difficulty.clamp(1, 5),
                        "paragraphs": paragraphs,
                        "linkedWordIds": [],
                        "linkedExpressionIds": [],
                        "wordFormMap": {},
                        "imageAsset": "",
                        "imageAlt": ""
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
                // Mastery is canonically single-stage; distribute selected mix types cleanly.
                let mix: Vec<InteractionType> = if self.mastery_mix.is_empty() {
                    vec![self.primary_interaction]
                } else {
                    self.mastery_mix.clone()
                };
                let count = self.items_per_stage.max(3);
                let mut items = Vec::new();
                for i in 0..count {
                    let it = mix[i % mix.len()];
                    items.push(it.default_item_json());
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
                // Canonical dialogue schema requires exact 1:1 ordering between learner response
                // turns (`interactionId`) and stage items.
                let mut item = self.primary_interaction.default_item_json();
                let item_id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        let id = CourseBundle::next_short_id("it");
                        if let Some(obj) = item.as_object_mut() {
                            obj.insert("id".to_string(), json!(id));
                        }
                        id
                    });
                json!({
                    "dialogueScene": {
                        "id": CourseBundle::next_short_id("scene"),
                        "title": self.name,
                        "characters": [
                            { "id": "ayse", "name": "Ayşe", "imageAsset": "" },
                            { "id": "learner", "name": "你", "imageAsset": "" }
                        ],
                        "turns": [
                            {
                                "id": CourseBundle::next_short_id("turn"),
                                "speakerId": "ayse",
                                "text": "Merhaba! Nasılsın?"
                            },
                            {
                                "id": CourseBundle::next_short_id("turn"),
                                "speakerId": "learner",
                                "text": "İyiyim, teşekkürler.",
                                "interactionId": item_id
                            }
                        ]
                    },
                    "stages": [{
                        "id": CourseBundle::next_short_id("st"),
                        "name": "对话回应",
                        "items": [item]
                    }]
                })
            }
            TemplateType::Intro | TemplateType::Practice => {
                // Canonical intro/practice lessons use `subLessons` (NOT flat `stages`).
                let mut stages = Vec::new();
                for i in 0..self.stage_count.max(1) {
                    let mut items = Vec::new();
                    for _ in 0..self.items_per_stage.max(1) {
                        items.push(self.primary_interaction.default_item_json());
                    }
                    stages.push(json!({
                        "id": CourseBundle::next_short_id("st"),
                        "name": format!("练习步骤 {}", i + 1),
                        "items": items
                    }));
                }
                json!({
                    "subLessons": [{
                        "id": CourseBundle::next_short_id("sl"),
                        "name": "教学环节 1",
                        "stages": stages
                    }],
                    "linkedGrammarPointIds": []
                })
            }
            TemplateType::Review => {
                // Canonical random review uses flat `stages` + valid `reviewPolicy` (`minItems`/`maxItems`).
                let count = self.items_per_stage.max(4);
                let mut items = Vec::new();
                for _ in 0..count {
                    items.push(self.primary_interaction.default_item_json());
                }
                json!({
                    "stages": [{
                        "id": CourseBundle::next_short_id("st"),
                        "name": "复习题池",
                        "items": items
                    }],
                    "reviewPolicy": {
                        "minItems": count.min(4),
                        "maxItems": count,
                        "typeWeights": {}
                    }
                })
            }
            TemplateType::Legacy => {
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

    crate::ui_kit::responsive_window("新建课时 / 功能课向导", ctx, [560.0, 420.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            let p_nl = crate::theme::palette(ui.ctx());
            crate::ui_kit::segmented_tabs(
                ui,
                &mut state.mode,
                &[
                    (NewLessonMode::Quick, Some(crate::icons::Icon::Plus), "快速新建"),
                    (NewLessonMode::Wizard, Some(crate::icons::Icon::Sparkles), "功能课三步向导"),
                ],
            );
            ui.add_space(6.0);

            match state.mode {
                NewLessonMode::Quick => {
                    let nw = crate::ui_kit::clamped_field_width(ui, 320.0, 120.0);
                    egui::Grid::new("quick_new_lesson_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("课时名称:");
                            ui.add(TextEdit::singleline(&mut state.name).desired_width(nw));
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
                                    let cur_tpl = state.template;
                                    for p in LESSON_PRESETS
                                        .iter()
                                        .filter(|p| p.template == cur_tpl)
                                    {
                                        ui.selectable_value(
                                            &mut state.preset_id,
                                            p.id.to_string(),
                                            format!("★ {} — {}", p.label, p.description),
                                        );
                                    }
                                    for p in LESSON_PRESETS
                                        .iter()
                                        .filter(|p| p.template != cur_tpl)
                                    {
                                        if ui
                                            .selectable_value(
                                                &mut state.preset_id,
                                                p.id.to_string(),
                                                format!("[{}] {} — {}", p.template.label(), p.label, p.description),
                                            )
                                            .clicked()
                                        {
                                            state.template = p.template;
                                        }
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
                    if let Some(clicked_step) = crate::ui_kit::step_indicator(
                        ui,
                        state.wizard_step,
                        &[
                            ("选课型与预设", ""),
                            ("阶段与题型配比", ""),
                            ("蓝图预览并创建", ""),
                        ],
                        p_nl.domain_editor,
                    ) {
                        state.wizard_step = clicked_step;
                    }
                    ui.add_space(6.0);

                    match state.wizard_step {
                        0 => {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("课时名称:");
                                let nw = crate::ui_kit::clamped_field_width(ui, 300.0, 90.0);
                                ui.add(TextEdit::singleline(&mut state.name).desired_width(nw));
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
                                    let cur_tpl = state.template;
                                    for p in LESSON_PRESETS
                                        .iter()
                                        .filter(|p| p.template == cur_tpl)
                                    {
                                        ui.selectable_value(
                                            &mut state.preset_id,
                                            p.id.to_string(),
                                            format!("★ {} — {}", p.label, p.description),
                                        );
                                    }
                                    for p in LESSON_PRESETS
                                        .iter()
                                        .filter(|p| p.template != cur_tpl)
                                    {
                                        if ui
                                            .selectable_value(
                                                &mut state.preset_id,
                                                p.id.to_string(),
                                                format!("[{}] {} — {}", p.template.label(), p.label, p.description),
                                            )
                                            .clicked()
                                        {
                                            state.template = p.template;
                                        }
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
                                            ui.label("阅读难度 (1-5):");
                                            ui.add(egui::DragValue::new(&mut state.reading_difficulty).range(1..=5));
                                            ui.end_row();
                                            ui.label("理解题数:");
                                            ui.add(egui::DragValue::new(&mut state.items_per_stage).range(1..=10));
                                            ui.end_row();
                                        }
                                        TemplateType::Mastery => {
                                            ui.label("测评题数:");
                                            ui.add(egui::DragValue::new(&mut state.items_per_stage).range(3..=20));
                                            ui.end_row();
                                            ui.label("题型配比:");
                                            ui.horizontal_wrapped(|ui| {
                                                for it in [
                                                    InteractionType::MultipleChoice,
                                                    InteractionType::FillBlank,
                                                    InteractionType::TranslateSentence,
                                                    InteractionType::ReorderSentence,
                                                    InteractionType::MultiSelect,
                                                    InteractionType::ReadAloud,
                                                ] {
                                                    let mut checked = state.mastery_mix.contains(&it);
                                                    if ui.checkbox(&mut checked, it.label()).changed() {
                                                        if checked {
                                                            if !state.mastery_mix.contains(&it) {
                                                                state.mastery_mix.push(it);
                                                            }
                                                        } else {
                                                            state.mastery_mix.retain(|x| *x != it);
                                                        }
                                                    }
                                                }
                                            });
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
                            let eff_tpl = state.effective_template();
                            let cache_hit = state
                                .cached_preview
                                .as_ref()
                                .is_some_and(|c| c.key.matches(state, store));
                            if !cache_hit {
                                let key = WizardPreviewKey::from_state(state, store);
                                let value = state.build_wizard_content(store);
                                state.cached_preview = Some(CachedWizardPreview {
                                    key,
                                    value,
                                    pretty_json: None,
                                });
                            }
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "蓝图结构预览：{}（{}）",
                                        state.name,
                                        eff_tpl.label()
                                    ))
                                    .strong(),
                                );
                                ui.checkbox(&mut state.show_raw_preview_json, "查看原始 JSON");
                            });
                            if state.show_raw_preview_json {
                                if let Some(cache) = state.cached_preview.as_mut() {
                                    if cache.pretty_json.is_none() {
                                        cache.pretty_json = Some(
                                            serde_json::to_string_pretty(&cache.value)
                                                .unwrap_or_default(),
                                        );
                                    }
                                }
                            }
                            ScrollArea::vertical()
                                .id_salt("wizard_preview_scroll")
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    if let Some(cache) = state.cached_preview.as_ref() {
                                        if state.show_raw_preview_json {
                                            ui.monospace(
                                                cache.pretty_json.as_deref().unwrap_or_default(),
                                            );
                                        } else {
                                            render_wizard_blueprint_summary(
                                                ui,
                                                eff_tpl,
                                                &cache.value,
                                            );
                                        }
                                    }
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
                            let eff_tpl = state.effective_template();
                            let name = if state.name.trim().is_empty() {
                                format!("新{}", eff_tpl.label())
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
                                let content = state.build_wizard_content(store);
                                store.add_lesson_with_content(
                                    &state.section_id,
                                    &state.unit_id,
                                    name,
                                    eff_tpl,
                                    content,
                                )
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
            }
        });

    if matches!(outcome, NewLessonOutcome::Created { .. }) || close_clicked {
        state.open = false;
    } else {
        state.open = open;
    }
    outcome
}

fn render_wizard_blueprint_summary(
    ui: &mut egui::Ui,
    tpl: TemplateType,
    content: &serde_json::Value,
) {
    ui.label(RichText::new(format!("课型模板：{} ({})", tpl.label(), tpl.as_str())).color(BRAND_TEAL));
    if let Some(subs) = content.get("subLessons").and_then(|v| v.as_array()) {
        for (i, sl) in subs.iter().enumerate() {
            let name = sl.get("name").and_then(|v| v.as_str()).unwrap_or("教学环节");
            let item_count: usize = sl
                .get("stages")
                .and_then(|v| v.as_array())
                .map(|sts| {
                    sts.iter()
                        .filter_map(|st| st.get("items").and_then(|v| v.as_array()).map(Vec::len))
                        .sum()
                })
                .unwrap_or(0);
            ui.label(format!("• 教学环节 {}：{name}（{item_count} 题）", i + 1));
        }
    }
    if let Some(phases) = content.get("listeningPhases").and_then(|v| v.as_array()) {
        for (i, ph) in phases.iter().enumerate() {
            let name = ph.get("name").and_then(|v| v.as_str()).unwrap_or("阶段");
            let pt = ph.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let cnt = ph.get("items").and_then(|v| v.as_array()).map(Vec::len).unwrap_or(0);
            ui.label(format!("• 听力阶段 {}：{name} [{pt}]（{cnt} 题）", i + 1));
        }
    }
    if let Some(rp) = content.get("readingPassage").and_then(|v| v.as_object()) {
        let pcnt = rp.get("paragraphs").and_then(|v| v.as_array()).map(Vec::len).unwrap_or(0);
        let diff = rp.get("difficulty").and_then(|v| v.as_u64()).unwrap_or(1);
        ui.label(format!("• 阅读短文：{pcnt} 段 · 难度 {diff}"));
    }
    if let Some(dlg) = content.get("dialogueScene").and_then(|v| v.as_object()) {
        let tcnt = dlg.get("turns").and_then(|v| v.as_array()).map(Vec::len).unwrap_or(0);
        ui.label(format!("• 情景对话：{tcnt} 轮对话"));
    }
    if let Some(pages) = content.get("pages").and_then(|v| v.as_array()) {
        ui.label(format!("• 导览页：{} 页", pages.len()));
    }
    if let Some(stages) = content.get("stages").and_then(|v| v.as_array()) {
        for (i, st) in stages.iter().enumerate() {
            let name = st.get("name").and_then(|v| v.as_str()).unwrap_or("步骤");
            let cnt = st.get("items").and_then(|v| v.as_array()).map(Vec::len).unwrap_or(0);
            ui.label(format!("• 教学步骤 {}：{name}（{cnt} 题）", i + 1));
        }
    }
}
