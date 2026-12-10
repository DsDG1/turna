//! Complete Teacher Mode:
//! 1. High-fidelity Learner Tryout Preview (all 17 interaction types + 5 interactive GuideBlocks
//!    + local audio playback + raster/SVG image preview + Turkish special-char bar + wrong-answer AI hint)
//! 2. Inline Teacher Authoring Flow (question cards + item-level AI chip + word-selector quick lesson generator)
//! 3. Teacher Simplified Vocab Table
//!
//! Mirrors `tool/gui/src/teacher/*`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, ScrollArea, TextEdit, Ui, Vec2};
use serde_json::{json, Value};
use turna_course_core::{
    arrange_choice, export_vocab_csv, import_vocab_csv, iter_lesson_interactions,
    matches_course_answer, merge_vocab_csv_rows, sample_review_pool, score_read_aloud,
    switch_runtime_type, CourseBundle, CourseStore, InteractionType, Lesson, ResourceKind,
    TemplateType, VocabEntry,
};

use crate::icons::Icon;
use crate::media_player::{show_audio_preview_bar_for_lang, show_image_preview_for_lang};
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{elevated_card, pill_badge, secondary_button, segmented_tabs};
use crate::views::blueprint::show_lesson_blueprint;
use crate::views::SelectedNode;

const TURKISH_CHARS: &[&str] = &["ç", "ğ", "ı", "İ", "ö", "ş", "ü", "Ç", "Ğ", "Ö", "Ş", "Ü"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TeacherSubMode {
    #[default]
    Tryout,
    InlineAuthor,
    VocabTable,
}

#[derive(Debug, Clone)]
pub enum TeacherAction {
    None,
    RequestItemAiRewrite {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        item_index: usize,
        instruction: String,
    },
}

pub struct TeacherViewState {
    pub sub_mode: TeacherSubMode,
    pub current_lesson_id: String,
    pub item_index: usize,
    pub guide_page_index: usize,
    pub typed_answer: String,
    pub selected_option: Option<usize>,
    pub selected_multi: BTreeSet<usize>,
    pub selected_bool: Option<bool>,
    pub reorder_picked: Vec<usize>,
    pub card_flipped: bool,
    pub suffix_step_reveal: BTreeMap<usize, usize>,
    pub classification_picks: BTreeMap<(usize, usize), String>,
    pub word_order_hide_optional: BTreeMap<usize, bool>,
    pub show_translate_hints: bool,
    pub review_pool_seed: u64,
    pub feedback: Option<(bool, String)>,
    pub correct_count: usize,
    pub answered_count: usize,

    // Inline authoring & word-selector sublesson generator
    pub word_picker_open: bool,
    pub word_picker_search: String,
    pub word_picker_selected: BTreeSet<String>,
    pub word_picker_gen_show_word: bool,
    pub word_picker_gen_mcq: bool,
    pub word_picker_gen_fill_blank: bool,
    pub word_picker_gen_type_word: bool,
    pub inline_add_type: InteractionType,
    pub preview_fix_suggest_enabled: bool,
    pub show_template_blueprint_inline: bool,
    pub show_technical_fields: bool,
    pub freeform_ai_instruction: String,
    pub teacher_vocab_search: String,
    pub teacher_vocab_notice: Option<(String, bool)>,
    undo_pending_base: Option<CourseBundle>,
    undo_last_touch: Option<Instant>,
}

impl Default for TeacherViewState {
    fn default() -> Self {
        Self {
            sub_mode: TeacherSubMode::Tryout,
            current_lesson_id: String::new(),
            item_index: 0,
            guide_page_index: 0,
            typed_answer: String::new(),
            selected_option: None,
            selected_multi: BTreeSet::new(),
            selected_bool: None,
            reorder_picked: Vec::new(),
            card_flipped: false,
            suffix_step_reveal: BTreeMap::new(),
            classification_picks: BTreeMap::new(),
            word_order_hide_optional: BTreeMap::new(),
            show_translate_hints: false,
            review_pool_seed: 0,
            feedback: None,
            correct_count: 0,
            answered_count: 0,
            word_picker_open: false,
            word_picker_search: String::new(),
            word_picker_selected: BTreeSet::new(),
            word_picker_gen_show_word: true,
            word_picker_gen_mcq: true,
            word_picker_gen_fill_blank: false,
            word_picker_gen_type_word: false,
            inline_add_type: InteractionType::MultipleChoice,
            preview_fix_suggest_enabled: true,
            show_template_blueprint_inline: false,
            show_technical_fields: false,
            freeform_ai_instruction: String::new(),
            teacher_vocab_search: String::new(),
            teacher_vocab_notice: None,
            undo_pending_base: None,
            undo_last_touch: None,
        }
    }
}

impl TeacherViewState {
    pub fn reset_for_course_switch(&mut self) {
        self.current_lesson_id.clear();
        self.reset_lesson("");
        self.word_picker_selected.clear();
        self.teacher_vocab_notice = None;
        self.undo_pending_base = None;
        self.undo_last_touch = None;
    }

    pub fn flush_pending_undo(&mut self, store: &mut CourseStore) {
        if let Some(base) = self.undo_pending_base.take() {
            self.undo_last_touch = None;
            store.push_undo_if_changed(base);
        }
    }

    fn record_debounced_undo(&mut self, store: &mut CourseStore, before: CourseBundle) {
        if store.bundle != before {
            if self.undo_pending_base.is_none() {
                self.undo_pending_base = Some(before);
            }
            self.undo_last_touch = Some(Instant::now());
        } else if let Some(last) = self.undo_last_touch {
            if last.elapsed() >= Duration::from_millis(800) {
                if let Some(base) = self.undo_pending_base.take() {
                    self.undo_last_touch = None;
                    store.push_undo_if_changed(base);
                }
            }
        }
    }
    fn reset_item(&mut self) {
        self.typed_answer.clear();
        self.selected_option = None;
        self.selected_multi.clear();
        self.selected_bool = None;
        self.reorder_picked.clear();
        self.card_flipped = false;
        self.show_translate_hints = false;
        self.feedback = None;
    }

    fn reset_lesson(&mut self, lesson_id: &str) {
        self.current_lesson_id = lesson_id.to_string();
        self.item_index = 0;
        self.guide_page_index = 0;
        self.correct_count = 0;
        self.answered_count = 0;
        self.suffix_step_reveal.clear();
        self.classification_picks.clear();
        self.word_order_hide_optional.clear();
        self.reset_item();
    }
}

pub fn show_teacher_view(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut TeacherViewState,
) -> TeacherAction {
    let mut action = TeacherAction::None;

    // Resolve target lesson ONLY when a Lesson is explicitly selected (preserving Section/Unit context!)
    let resolved_ids = match selected {
        SelectedNode::Lesson {
            section_id,
            unit_id,
            lesson_id,
        } if find_lesson(store, section_id, unit_id, lesson_id).is_some() => {
            Some((section_id.clone(), unit_id.clone(), lesson_id.clone()))
        }
        _ => None,
    };
    let cur_lesson_id = resolved_ids
        .as_ref()
        .map(|(_, _, l)| l.clone())
        .unwrap_or_default();
    let mut next_selected: Option<SelectedNode> = None;

    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.add(Icon::GraduationCap.widget(20.0, p.accent_text));
        ui.heading("教师工作台");
        ui.add_space(6.0);
        segmented_tabs(
            ui,
            &mut state.sub_mode,
            &[
                (TeacherSubMode::Tryout, Some(Icon::Play), "试做预览"),
                (TeacherSubMode::InlineAuthor, Some(Icon::Pencil), "内联出题"),
                (TeacherSubMode::VocabTable, Some(Icon::BookOpen), "教师词库"),
            ],
        );
        ui.separator();

        if state.sub_mode != TeacherSubMode::VocabTable {
            let cur_label = resolved_ids
                .as_ref()
                .and_then(|(sid, uid, lid)| find_lesson(store, sid, uid, lid))
                .map(|l| format!("{} ({})", l.name, l.template_type().label()))
                .unwrap_or_else(|| "请选择课时".to_string());
            egui::ComboBox::from_id_salt("teacher_lesson_picker")
                .selected_text(cur_label)
                .width(260.0)
                .show_ui(ui, |ui| {
                    for s in &store.bundle.sections {
                        for u in &s.units {
                            for l in &u.lessons {
                                let label = format!("{} / {} / {}", s.name, u.name, l.name);
                                let is_cur = cur_lesson_id == l.id;
                                if ui.selectable_label(is_cur, label).clicked() {
                                    next_selected = Some(SelectedNode::Lesson {
                                        section_id: s.id.clone(),
                                        unit_id: u.id.clone(),
                                        lesson_id: l.id.clone(),
                                    });
                                }
                            }
                        }
                    }
                });
            if state.sub_mode == TeacherSubMode::Tryout
                && !cur_lesson_id.is_empty()
                && secondary_button(ui, Some(Icon::RefreshCw), "重新试做").clicked()
            {
                state.reset_lesson(&cur_lesson_id);
            }
        }
    });
    if let Some(ns) = next_selected {
        state.flush_pending_undo(store);
        *selected = ns;
    }
    ui.separator();

    match state.sub_mode {
        TeacherSubMode::VocabTable => {
            show_teacher_vocab_table(ui, store, state);
            return action;
        }
        TeacherSubMode::InlineAuthor => {
            if let Some((sid, uid, lid)) = resolved_ids {
                action = show_teacher_inline_author(ui, store, &sid, &uid, &lid, state);
            } else {
                show_pick_lesson_context_prompt(ui, store, selected);
            }
            return action;
        }
        TeacherSubMode::Tryout => {}
    }

    let Some((sid, uid, lid)) = resolved_ids else {
        show_pick_lesson_context_prompt(ui, store, selected);
        return action;
    };
    let Some(lesson) = find_lesson(store, &sid, &uid, &lid).cloned() else {
        return action;
    };

    if state.current_lesson_id != lesson.id {
        state.flush_pending_undo(store);
        state.reset_lesson(&lesson.id);
    }

    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.clone();

    // 1. Guide pages interactive preview (with all 5 canonical & legacy GuideBlock types)
    if let Some(pages) = lesson.content.get("pages").and_then(Value::as_array) {
        if !pages.is_empty() {
            show_interactive_guide_preview(ui, pages, state);
            return action;
        }
    }

    // Build item list (supporting `reviewPolicy` weighted pool sampling)
    let raw_items: Vec<Value> = iter_lesson_interactions(&lesson)
        .into_iter()
        .cloned()
        .collect();
    let sampled_items: Vec<Value> = if let Some(rp) = lesson.content.get("reviewPolicy") {
        let pool = if !raw_items.is_empty() {
            raw_items.clone()
        } else {
            collect_review_pool_from_store(store, &sid, &uid, rp)
        };
        sample_review_pool(&pool, Some(rp), Some(state.review_pool_seed))
    } else {
        raw_items
    };

    if lesson.content.contains_key("reviewPolicy") {
        ui.horizontal(|ui| {
            ui.colored_label(
                BRAND_TEAL,
                format!("复习加权抽题池：已抽 {} 题 (seed={})", sampled_items.len(), state.review_pool_seed),
            );
            if ui.small_button("重新随机抽题").clicked() {
                state.review_pool_seed = state.review_pool_seed.wrapping_add(1);
                state.item_index = 0;
                state.reset_item();
            }
        });
        ui.separator();
    }

    // 2. Reading passage header (with image preview using unified language resolver)
    if let Some(passage) = lesson.content.get("readingPassage") {
        let title = passage.get("title").and_then(Value::as_str).unwrap_or("阅读材料");
        egui::CollapsingHeader::new(format!("阅读篇章：{title}"))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(img) = passage.get("imageAsset").and_then(Value::as_str) {
                    show_image_preview_for_lang(
                        ui,
                        course_dir.as_deref(),
                        &lang,
                        img,
                        Vec2::new(360.0, 200.0),
                    );
                }
                if let Some(alt) = passage.get("imageAlt").and_then(Value::as_str) {
                    if !alt.trim().is_empty() {
                        ui.label(RichText::new(format!("插图说明：{alt}")).small().weak());
                    }
                }
                if let Some(paras) = passage.get("paragraphs").and_then(Value::as_array) {
                    for p in paras.iter().filter_map(Value::as_str) {
                        ui.label(p);
                        ui.add_space(4.0);
                    }
                }
            });
        ui.separator();
    }

    // 3. Dialogue scene header (character avatars + interleaved interactive turn links)
    if let Some(scene) = lesson.content.get("dialogueScene") {
        let title = scene.get("title").and_then(Value::as_str).unwrap_or("情景对话");
        let char_info: BTreeMap<&str, (&str, Option<&str>)> = scene
            .get("characters")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        Some((
                            c.get("id")?.as_str()?,
                            (
                                c.get("name")?.as_str()?,
                                c.get("imageAsset").and_then(Value::as_str),
                            ),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        egui::CollapsingHeader::new(format!("情景对话：{title}"))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(turns) = scene.get("turns").and_then(Value::as_array) {
                    for t in turns {
                        let spk_id = t.get("speakerId").and_then(Value::as_str).unwrap_or("");
                        let (spk, avatar) = char_info
                            .get(spk_id)
                            .copied()
                            .unwrap_or((spk_id, None));
                        ui.horizontal(|ui| {
                            if let Some(av) = avatar {
                                if !av.trim().is_empty() {
                                    show_image_preview_for_lang(
                                        ui,
                                        course_dir.as_deref(),
                                        &lang,
                                        av,
                                        Vec2::new(28.0, 28.0),
                                    );
                                }
                            }
                            ui.colored_label(BRAND_TEAL, RichText::new(format!("{spk}:")).strong());
                            if let Some(iid) = t.get("interactionId").and_then(Value::as_str) {
                                let linked_idx = sampled_items.iter().position(|it| {
                                    it.get("id").and_then(Value::as_str) == Some(iid)
                                });
                                if let Some(target_idx) = linked_idx {
                                    let is_cur = state.item_index == target_idx;
                                    if ui
                                        .selectable_label(
                                            is_cur,
                                            format!("[互动回应题 #{}: {iid}]", target_idx + 1),
                                        )
                                        .clicked()
                                    {
                                        state.item_index = target_idx;
                                        state.reset_item();
                                    }
                                } else {
                                    ui.colored_label(WARN_AMBER, format!("[未找到互动题: {iid}]"));
                                }
                            } else if let Some(txt) = t.get("text").and_then(Value::as_str) {
                                ui.label(txt);
                            }
                        });
                    }
                }
            });
        ui.separator();
    }

    // 4. Listening phases header (audio playback + transcript)
    if let Some(phases) = lesson.content.get("listeningPhases").and_then(Value::as_array) {
        if !phases.is_empty() {
            egui::CollapsingHeader::new(format!("听力阶段音频 ({} 段)", phases.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for (idx, ph) in phases.iter().enumerate() {
                        let pname = ph
                            .get("name")
                            .or_else(|| ph.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or("听力阶段");
                        ui.horizontal(|ui| {
                            ui.strong(format!("#{} {pname}", idx + 1));
                            if let Some(audio) = ph.get("audioAsset").and_then(Value::as_str) {
                                show_audio_preview_bar_for_lang(ui, course_dir.as_deref(), &lang, audio);
                            }
                        });
                        if let Some(tr) = ph.get("transcript").and_then(Value::as_str) {
                            if !tr.trim().is_empty() {
                                egui::CollapsingHeader::new("查看原文")
                                    .id_salt(format!("teacher_lp_tr_{idx}"))
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        ui.label(tr);
                                    });
                            }
                        }
                    }
                });
            ui.separator();
        }
    }

    let items = &sampled_items;
    if items.is_empty() {
        ui.colored_label(
            WARN_AMBER,
            "该课时为空（无互动题项），可切换至「内联出题」或编辑视图添加题目。",
        );
        return action;
    }

    if state.item_index >= items.len() {
        state.item_index = items.len() - 1;
    }

    // Progress header
    let progress = (state.item_index + 1) as f32 / items.len() as f32;
    ui.horizontal(|ui| {
        ui.label(format!("进度：第 {} / {} 题", state.item_index + 1, items.len()));
        ui.add(egui::ProgressBar::new(progress).desired_width(240.0));
        ui.weak(format!(
            "已答 {} 题 · 正确 {} 题",
            state.answered_count, state.correct_count
        ));
    });
    ui.add_space(8.0);

    let item = &items[state.item_index];
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    ScrollArea::vertical()
        .id_salt("teacher_tryout_card_scroll")
        .show(ui, |ui| {
            let card_w = ui.available_width().min(680.0);
            ui.allocate_ui(Vec2::new(card_w, 0.0), |ui| {
                elevated_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let label = InteractionType::from_str_opt(rt)
                            .map(|t| t.label())
                            .unwrap_or(rt);
                        pill_badge(ui, label, p.accent, Color32::WHITE);
                        ui.label(RichText::new(rt).monospace().size(11.5).color(p.text_muted));
                        if let Some(id) = item.get("id").and_then(Value::as_str) {
                            ui.label(RichText::new(id).monospace().size(11.5).color(p.text_muted));
                        }
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);

                // Common media preview on the item (singular + plural audioAssets/imageAssets)
                if let Some(audio) = item.get("audioAsset").and_then(Value::as_str) {
                    show_audio_preview_bar_for_lang(ui, course_dir.as_deref(), &lang, audio);
                }
                if let Some(audios) = item.get("audioAssets").and_then(Value::as_array) {
                    for a in audios.iter().filter_map(Value::as_str) {
                        show_audio_preview_bar_for_lang(ui, course_dir.as_deref(), &lang, a);
                    }
                }
                if let Some(img) = item.get("imageAsset").and_then(Value::as_str) {
                    show_image_preview_for_lang(
                        ui,
                        course_dir.as_deref(),
                        &lang,
                        img,
                        Vec2::new(320.0, 200.0),
                    );
                }
                if let Some(imgs) = item.get("imageAssets").and_then(Value::as_array) {
                    ui.horizontal_wrapped(|ui| {
                        for im in imgs.iter().filter_map(Value::as_str) {
                            show_image_preview_for_lang(
                                ui,
                                course_dir.as_deref(),
                                &lang,
                                im,
                                Vec2::new(220.0, 160.0),
                            );
                        }
                    });
                }

                match rt {
                    "showWord" => {
                        let word_id = item.get("wordId").and_then(Value::as_str).unwrap_or("");
                        let vocab_entry = store.bundle.vocab.iter().find(|v| v.id == word_id);
                        let term = item
                            .get("term")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| vocab_entry.map(|v| v.term.as_str()))
                            .unwrap_or(word_id);
                        let trans = item
                            .get("translation")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| vocab_entry.map(|v| v.translation.as_str()))
                            .unwrap_or("");
                        let pron = item
                            .get("pronunciation")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| vocab_entry.and_then(|v| v.pronunciation.as_deref()))
                            .unwrap_or("");
                        if let Some(v) = vocab_entry {
                            if let Some(a) = v.extra.get("audioAsset").and_then(Value::as_str) {
                                show_audio_preview_bar_for_lang(ui, course_dir.as_deref(), &lang, a);
                            }
                            if item.get("imageAsset").is_none() {
                                if let Some(img) = v.extra.get("imageAsset").and_then(Value::as_str) {
                                    show_image_preview_for_lang(
                                        ui,
                                        course_dir.as_deref(),
                                        &lang,
                                        img,
                                        Vec2::new(260.0, 160.0),
                                    );
                                }
                            }
                        }
                        ui.heading(term);
                        if !pron.is_empty() {
                            ui.weak(format!("/{pron}/"));
                        }
                        ui.add_space(6.0);
                        ui.label(RichText::new(trans).size(16.0));
                        if let Some(ctx_txt) = item.get("context").and_then(Value::as_str) {
                            if !ctx_txt.trim().is_empty() {
                                ui.add_space(4.0);
                                ui.weak(format!("语境：{ctx_txt}"));
                            }
                        }
                        if let Some(ex) = item.get("example").and_then(Value::as_str) {
                            if !ex.trim().is_empty() {
                                ui.add_space(6.0);
                                ui.weak(format!("例句：{ex}"));
                            }
                        }
                    }
                    "showExpression" => {
                        let expr_id = item.get("expressionId").and_then(Value::as_str).unwrap_or("");
                        let expr_entry = store.bundle.expressions.iter().find(|e| e.id == expr_id);
                        let term = item
                            .get("term")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| expr_entry.map(|e| e.term.as_str()))
                            .unwrap_or(expr_id);
                        let trans = item
                            .get("translation")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| expr_entry.map(|e| e.translation.as_str()))
                            .unwrap_or("");
                        ui.heading(term);
                        ui.add_space(6.0);
                        ui.label(RichText::new(trans).size(16.0));
                    }
                    "grammarTip" => {
                        let gp_id = item.get("grammarPointId").and_then(Value::as_str).unwrap_or("");
                        let gp_entry = store.bundle.grammar_points.iter().find(|g| g.id == gp_id);
                        let title = item
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| gp_entry.map(|g| g.title.as_str()))
                            .unwrap_or("语法提示");
                        let body = item
                            .get("explanation")
                            .or_else(|| item.get("body"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| gp_entry.map(|g| g.explanation.as_str()))
                            .unwrap_or("");
                        ui.heading(title);
                        ui.add_space(6.0);
                        ui.label(body);
                    }
                    "multipleChoice" | "listenAndPick" | "readingMcq" => {
                        let prompt = item
                            .get("prompt")
                            .and_then(Value::as_str)
                            .unwrap_or("请选择正确答案");
                        ui.heading(prompt);
                        ui.add_space(8.0);
                        let options: Vec<&str> = item
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        for (i, opt) in options.iter().enumerate() {
                            let chosen = state.selected_option == Some(i);
                            if ui.selectable_label(chosen, format!("{}. {opt}", i + 1)).clicked() {
                                state.selected_option = Some(i);
                            }
                        }
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let correct_idx = item
                                .get("correctIndex")
                                .and_then(Value::as_u64)
                                .unwrap_or(0) as usize;
                            let ok = state.selected_option == Some(correct_idx);
                            state.answered_count += 1;
                            if ok {
                                state.correct_count += 1;
                                state.feedback = Some((true, "回答正确！".to_string()));
                            } else {
                                let right = options.get(correct_idx).copied().unwrap_or("?");
                                state.feedback = Some((false, format!("正确答案：{right}")));
                            }
                        }
                    }
                    "multiSelect" => {
                        let prompt = item
                            .get("prompt")
                            .and_then(Value::as_str)
                            .unwrap_or("请选择所有正确选项");
                        ui.heading(prompt);
                        ui.add_space(8.0);
                        let options: Vec<&str> = item
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        for (i, opt) in options.iter().enumerate() {
                            let mut checked = state.selected_multi.contains(&i);
                            if ui.checkbox(&mut checked, format!("{}. {opt}", i + 1)).changed() {
                                if checked {
                                    state.selected_multi.insert(i);
                                } else {
                                    state.selected_multi.remove(&i);
                                }
                            }
                        }
                        let min_sel = item
                            .get("minSelections")
                            .or_else(|| item.get("minSelect"))
                            .and_then(Value::as_u64)
                            .map(|n| n as usize);
                        let max_sel = item
                            .get("maxSelections")
                            .or_else(|| item.get("maxSelect"))
                            .and_then(Value::as_u64)
                            .map(|n| n as usize);
                        if min_sel.is_some() || max_sel.is_some() {
                            ui.weak(format!(
                                "选择约束：最少 {} 项 / 最多 {} 项（当前已选 {} 项）",
                                min_sel.map(|n| n.to_string()).unwrap_or_else(|| "不限".to_string()),
                                max_sel.map(|n| n.to_string()).unwrap_or_else(|| "不限".to_string()),
                                state.selected_multi.len()
                            ));
                        }
                        ui.add_space(8.0);
                        if ui.button("✓ 提交多选判定").clicked() {
                            if let Some(mn) = min_sel {
                                if state.selected_multi.len() < mn {
                                    state.feedback = Some((false, format!("请至少选择 {mn} 项")));
                                }
                            }
                            if let Some(mx) = max_sel {
                                if state.selected_multi.len() > mx {
                                    state.feedback = Some((false, format!("最多只能选择 {mx} 项")));
                                }
                            }
                            let bounds_ok = min_sel.is_none_or(|mn| state.selected_multi.len() >= mn)
                                && max_sel.is_none_or(|mx| state.selected_multi.len() <= mx);
                            if bounds_ok {
                                let expected: BTreeSet<usize> = item
                                    .get("correctIndices")
                                    .and_then(Value::as_array)
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(Value::as_u64)
                                            .map(|n| n as usize)
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let ok = state.selected_multi == expected;
                                state.answered_count += 1;
                                if ok {
                                    state.correct_count += 1;
                                    state.feedback = Some((true, "多选完全正确！".to_string()));
                                } else {
                                    let labels: Vec<&str> = expected
                                        .iter()
                                        .filter_map(|i| options.get(*i).copied())
                                        .collect();
                                    state.feedback =
                                        Some((false, format!("正确答案：{}", labels.join(" / "))));
                                }
                            }
                        }
                    }
                    "listenOnly" => {
                        let prompt = item
                            .get("prompt")
                            .and_then(Value::as_str)
                            .unwrap_or("请仔细聆听本段音频");
                        ui.heading(prompt);
                        if let Some(tr) = item.get("transcript").and_then(Value::as_str) {
                            if !tr.is_empty() {
                                egui::CollapsingHeader::new("展开听力原文")
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        ui.label(tr);
                                    });
                            }
                        }
                        if ui.button("✓ 已听完").clicked() {
                            state.answered_count += 1;
                            state.correct_count += 1;
                            state.feedback = Some((true, "已完成聆听".to_string()));
                        }
                    }
                    "ankiCard" | "ankiHtmlCard" => {
                        let front = item
                            .get("front")
                            .or_else(|| item.get("frontHtml"))
                            .and_then(Value::as_str)
                            .unwrap_or("(空正面)");
                        let back = item
                            .get("back")
                            .or_else(|| item.get("backHtml"))
                            .and_then(Value::as_str)
                            .unwrap_or("(空背面)");
                        let front_text = if rt == "ankiHtmlCard" {
                            strip_html_tags(front)
                        } else {
                            front.to_string()
                        };
                        let back_text = if rt == "ankiHtmlCard" {
                            strip_html_tags(back)
                        } else {
                            back.to_string()
                        };
                        ui.label(RichText::new("正面 (Front):").small().weak());
                        ui.heading(&front_text);
                        if let Some(fimgs) = item.get("frontImageAssets").and_then(Value::as_array) {
                            for img in fimgs.iter().filter_map(Value::as_str) {
                                show_image_preview_for_lang(
                                    ui,
                                    course_dir.as_deref(),
                                    &lang,
                                    img,
                                    Vec2::new(260.0, 160.0),
                                );
                            }
                        }
                        if let Some(fauds) = item.get("frontAudioAssets").and_then(Value::as_array) {
                            for aud in fauds.iter().filter_map(Value::as_str) {
                                show_audio_preview_bar_for_lang(ui, course_dir.as_deref(), &lang, aud);
                            }
                        }
                        ui.add_space(8.0);
                        if !state.card_flipped {
                            if ui.button("🔄 翻面查看答案").clicked() {
                                state.card_flipped = true;
                            }
                        } else {
                            ui.separator();
                            ui.label(RichText::new("背面 (Back):").small().weak());
                            ui.label(RichText::new(&back_text).size(16.0));
                            if let Some(bimgs) = item.get("backImageAssets").and_then(Value::as_array) {
                                for img in bimgs.iter().filter_map(Value::as_str) {
                                    show_image_preview_for_lang(
                                        ui,
                                        course_dir.as_deref(),
                                        &lang,
                                        img,
                                        Vec2::new(260.0, 160.0),
                                    );
                                }
                            }
                            if let Some(bauds) = item.get("backAudioAssets").and_then(Value::as_array) {
                                for aud in bauds.iter().filter_map(Value::as_str) {
                                    show_audio_preview_bar_for_lang(ui, course_dir.as_deref(), &lang, aud);
                                }
                            }
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if ui.button("✅ 已记住 (Good)").clicked() {
                                    state.answered_count += 1;
                                    state.correct_count += 1;
                                    state.feedback = Some((true, "标记为已掌握".to_string()));
                                }
                                if ui.button("🔁 再来一次 (Again)").clicked() {
                                    state.answered_count += 1;
                                    state.feedback = Some((false, "标记为需加强记忆".to_string()));
                                }
                            });
                        }
                    }
                    "readingTrueFalse" => {
                        let stmt = item.get("statement").and_then(Value::as_str).unwrap_or("");
                        ui.heading(stmt);
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(state.selected_bool == Some(true), "✓ 正确 (True)")
                                .clicked()
                            {
                                state.selected_bool = Some(true);
                            }
                            if ui
                                .selectable_label(state.selected_bool == Some(false), "✕ 错误 (False)")
                                .clicked()
                            {
                                state.selected_bool = Some(false);
                            }
                        });
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let ans = item.get("answer").and_then(Value::as_bool).unwrap_or(true);
                            let ok = state.selected_bool == Some(ans);
                            state.answered_count += 1;
                            if ok {
                                state.correct_count += 1;
                                state.feedback = Some((true, "判断正确！".to_string()));
                            } else {
                                state.feedback = Some((
                                    false,
                                    format!(
                                        "正确答案：{}",
                                        if ans { "正确 (True)" } else { "错误 (False)" }
                                    ),
                                ));
                            }
                        }
                    }
                    "fillBlank" | "typeTheWord" | "translateSentence" | "readingShortAnswer"
                    | "imageRecall" | "dictation" => {
                        let prompt = item
                            .get("sentence")
                            .or_else(|| item.get("source"))
                            .or_else(|| item.get("prompt"))
                            .and_then(Value::as_str)
                            .unwrap_or(if rt == "dictation" {
                                "请听音频并输入听写内容"
                            } else if rt == "imageRecall" {
                                "请看图输入对应词语"
                            } else {
                                "请输入答案"
                            });
                        ui.heading(prompt);
                        if let Some(hint) = item.get("hint").and_then(Value::as_str) {
                            if !hint.is_empty() {
                                ui.weak(format!("提示：{hint}"));
                            }
                        }
                        if let Some(hints_arr) = item.get("hints").and_then(Value::as_array) {
                            let h_list: Vec<&str> = hints_arr.iter().filter_map(Value::as_str).collect();
                            if !h_list.is_empty() {
                                if ui.small_button(if state.show_translate_hints { "隐藏提示词" } else { "查看提示词" }).clicked() {
                                    state.show_translate_hints = !state.show_translate_hints;
                                }
                                if state.show_translate_hints {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.weak("点击提示词追加:");
                                        for h in h_list {
                                            if ui.small_button(h).clicked() {
                                                if !state.typed_answer.is_empty()
                                                    && !state.typed_answer.ends_with(' ')
                                                {
                                                    state.typed_answer.push(' ');
                                                }
                                                state.typed_answer.push_str(h);
                                            }
                                        }
                                    });
                                }
                            }
                        }
                        // Choice-mode chips for fillBlank (`choices` canonical + `options` fallback)
                        if rt == "fillBlank" {
                            if let Some(opts) = item
                                .get("choices")
                                .or_else(|| item.get("options"))
                                .and_then(Value::as_array)
                            {
                                let opt_strs: Vec<&str> = opts.iter().filter_map(Value::as_str).collect();
                                if !opt_strs.is_empty() {
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.weak("词块快选:");
                                        for opt in opt_strs {
                                            if ui.button(opt).clicked() {
                                                state.typed_answer = opt.to_string();
                                            }
                                        }
                                    });
                                }
                            }
                        }
                        // ImageRecall flip card option when `answerText` is used
                        if rt == "imageRecall" {
                            if let Some(ans_text) = item.get("answerText").and_then(Value::as_str) {
                                if !ans_text.trim().is_empty() {
                                    if !state.card_flipped {
                                        if ui.small_button("翻面查看答案卡").clicked() {
                                            state.card_flipped = true;
                                        }
                                    } else {
                                        ui.colored_label(BRAND_TEAL, format!("看图参考答案：{ans_text}"));
                                    }
                                }
                            }
                        }
                        ui.add_space(6.0);
                        ui.add(
                            TextEdit::singleline(&mut state.typed_answer)
                                .hint_text("输入答案（支持土耳其语 İ/ı 大小写与标点容错）...")
                                .desired_width(380.0),
                        );
                        show_turkish_char_bar(ui, &mut state.typed_answer);
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let canonical = item
                                .get("answer")
                                .or_else(|| item.get("answerText"))
                                .or_else(|| item.get("expected"))
                                .or_else(|| item.get("expectedAnswer"))
                                .or_else(|| item.get("transcript"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let accepted: Vec<String> = item
                                .get("acceptedAnswers")
                                .and_then(Value::as_array)
                                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                                .unwrap_or_default();
                            let ok = matches_course_answer(&state.typed_answer, canonical, &accepted);
                            state.answered_count += 1;
                            if ok {
                                state.correct_count += 1;
                                state.feedback = Some((true, format!("正确！（标准答案：{canonical}）")));
                            } else {
                                state.feedback = Some((false, format!("未匹配，参考答案：{canonical}")));
                            }
                        }
                    }
                    "reorderSentence" => {
                        let prompt = item
                            .get("prompt")
                            .and_then(Value::as_str)
                            .unwrap_or("请按正确顺序点击词块");
                        ui.heading(prompt);
                        let scrambled: Vec<&str> = item
                            .get("scrambled")
                            .or_else(|| item.get("tokens"))
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        let correct: Vec<&str> = item
                            .get("correct")
                            .or_else(|| item.get("tokens"))
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        ui.add_space(6.0);
                        let built: String = state
                            .reorder_picked
                            .iter()
                            .filter_map(|&i| scrambled.get(i).copied())
                            .collect::<Vec<_>>()
                            .join(" ");
                        ui.label(RichText::new(format!("已拼接：{built}")).strong());
                        ui.horizontal_wrapped(|ui| {
                            for (i, tok) in scrambled.iter().enumerate() {
                                let used = state.reorder_picked.contains(&i);
                                if ui.add_enabled(!used, egui::Button::new(*tok)).clicked() {
                                    state.reorder_picked.push(i);
                                }
                            }
                            if !state.reorder_picked.is_empty()
                                && ui.small_button("撤回一词").clicked()
                            {
                                state.reorder_picked.pop();
                            }
                            if ui.small_button("重置").clicked() {
                                state.reorder_picked.clear();
                            }
                        });
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let expected = correct.join(" ");
                            let accepted: Vec<String> = item
                                .get("acceptedAnswers")
                                .and_then(Value::as_array)
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let ok = matches_course_answer(&built, &expected, &accepted);
                            state.answered_count += 1;
                            if ok {
                                state.correct_count += 1;
                                state.feedback = Some((true, "语序完全正确！".to_string()));
                            } else {
                                state.feedback = Some((false, format!("参考语序：{expected}")));
                            }
                        }
                    }
                    "readAloud" => {
                        let target = item.get("targetText").and_then(Value::as_str).unwrap_or("");
                        let prompt = item
                            .get("prompt")
                            .and_then(Value::as_str)
                            .unwrap_or("模拟语音识别结果以验证 LCS 朗读评分");
                        ui.heading(target);
                        ui.weak(prompt);
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut state.typed_answer)
                                    .hint_text("输入模拟听写文本（如 merhaba nasilsiniz）...")
                                    .desired_width(320.0),
                            );
                            if ui
                                .small_button("填入目标句")
                                .on_hover_text("快速填入目标朗读句以验证 100% 评分")
                                .clicked()
                            {
                                state.typed_answer = target.to_string();
                            }
                        });
                        show_turkish_char_bar(ui, &mut state.typed_answer);
                        ui.add_space(8.0);
                        if ui.button("🎙 评分 (LCS)").clicked() {
                            let score = score_read_aloud(target, &state.typed_answer);
                            state.answered_count += 1;
                            if score.passed {
                                state.correct_count += 1;
                            }
                            let pct = (score.ratio * 100.0).round() as i32;
                            let words_summary: String = score
                                .words
                                .iter()
                                .map(|w| {
                                    if w.matched {
                                        format!("✓{}", w.word)
                                    } else {
                                        format!("✕{}", w.word)
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join(" ");
                            state.feedback = Some((
                                score.passed,
                                format!("命中率 {pct}%（阈值 60%）· {words_summary}"),
                            ));
                        }
                    }
                    _ => {
                        ui.label("未知扩展题型（JSON 预览）：");
                        ui.monospace(serde_json::to_string_pretty(item).unwrap_or_default());
                    }
                }

                if let Some((ok, msg)) = &state.feedback {
                    ui.add_space(10.0);
                    let (bg, fg) = if *ok {
                        (p.success_subtle, p.success)
                    } else {
                        (p.danger_subtle, p.danger)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(egui::Stroke::new(1.0_f32, fg))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(fg, RichText::new(msg).strong());
                                if !*ok
                                    && state.preview_fix_suggest_enabled
                                    && secondary_button(
                                        ui,
                                        Some(Icon::Sparkles),
                                        "AI 优化歧义题干/干扰项",
                                    )
                                    .clicked()
                                {
                                    action = TeacherAction::RequestItemAiRewrite {
                                        section_id: sid.clone(),
                                        unit_id: uid.clone(),
                                        lesson_id: lid.clone(),
                                        item_index: state.item_index,
                                        instruction: "优化该题题干清晰度与干扰项合理性，避免歧义"
                                            .to_string(),
                                    };
                                }
                            });
                        });
                }
                });
            });
        });

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(state.item_index > 0, egui::Button::new("⬅ 上一题"))
            .clicked()
        {
            state.item_index -= 1;
            state.reset_item();
        }
        if ui
            .add_enabled(state.item_index + 1 < items.len(), egui::Button::new("下一题 ➡"))
            .clicked()
        {
            state.item_index += 1;
            state.reset_item();
        }
    });
    action
}

fn show_turkish_char_bar(ui: &mut Ui, buf: &mut String) {
    ui.horizontal_wrapped(|ui| {
        ui.weak("土语字符:");
        for ch in TURKISH_CHARS {
            if ui.small_button(*ch).clicked() {
                buf.push_str(ch);
            }
        }
    });
}

fn show_interactive_guide_preview(ui: &mut Ui, pages: &[Value], state: &mut TeacherViewState) {
    if state.guide_page_index >= pages.len() {
        state.guide_page_index = pages.len() - 1;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "📄 导览交互预览 · 第 {} / {} 页",
                state.guide_page_index + 1,
                pages.len()
            ))
            .strong()
            .color(BRAND_TEAL),
        );
        if ui
            .add_enabled(state.guide_page_index > 0, egui::Button::new("⬅ 上一页"))
            .clicked()
        {
            state.guide_page_index -= 1;
        }
        if ui
            .add_enabled(
                state.guide_page_index + 1 < pages.len(),
                egui::Button::new("下一页 ➡"),
            )
            .clicked()
        {
            state.guide_page_index += 1;
        }
    });
    ui.separator();

    let p = &pages[state.guide_page_index];
    ScrollArea::vertical().show(ui, |ui| {
        let title = p.get("title").and_then(Value::as_str).unwrap_or("(无标题)");
        let kicker = p.get("kicker").and_then(Value::as_str).unwrap_or("");
        let body = p
            .get("intro")
            .or_else(|| p.get("body"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !kicker.is_empty() {
            ui.colored_label(BRAND_TEAL, RichText::new(kicker).small().strong());
        }
        ui.heading(title);
        if !body.is_empty() {
            ui.label(body);
        }
        ui.add_space(8.0);

        if let Some(blocks) = p.get("blocks").and_then(Value::as_array) {
            for (b_idx, block) in blocks.iter().enumerate() {
                let btype = block
                    .get("runtimeType")
                    .or_else(|| block.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("text");
                egui::Frame::group(ui.style()).show(ui, |ui| match btype {
                    "text" => {
                        if let Some(h) = block
                            .get("title")
                            .or_else(|| block.get("heading"))
                            .and_then(Value::as_str)
                        {
                            if !h.is_empty() {
                                ui.strong(h);
                            }
                        }
                        let t = block
                            .get("body")
                            .or_else(|| block.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        ui.label(t);
                    }
                    "terms" => {
                        if let Some(t) = block.get("title").and_then(Value::as_str) {
                            ui.strong(t);
                        }
                        if let Some(items) = block.get("items").and_then(Value::as_array) {
                            for it in items {
                                let term = it
                                    .get("text")
                                    .or_else(|| it.get("term"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let meaning = it
                                    .get("translation")
                                    .or_else(|| it.get("meaning"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let note = it.get("note").and_then(Value::as_str).unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.colored_label(BRAND_TEAL, RichText::new(term).strong());
                                    ui.label(meaning);
                                    if !note.is_empty() {
                                        ui.weak(format!("({note})"));
                                    }
                                });
                            }
                        }
                    }
                    "classification" => {
                        let prompt = block
                            .get("instruction")
                            .or_else(|| block.get("prompt"))
                            .or_else(|| block.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or("分类练习");
                        ui.strong(prompt);
                        // Canonical categories: [{id, label, description}] or legacy string array
                        let cats: Vec<(String, String)> = block
                            .get("categories")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(|c| {
                                        if let Some(s) = c.as_str() {
                                            Some((s.to_string(), s.to_string()))
                                        } else {
                                            let id = c.get("id")?.as_str()?.to_string();
                                            let lbl = c
                                                .get("label")
                                                .and_then(Value::as_str)
                                                .unwrap_or(&id)
                                                .to_string();
                                            Some((id, lbl))
                                        }
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let cards = block
                            .get("cards")
                            .or_else(|| block.get("items"))
                            .and_then(Value::as_array);
                        let mut all_correct = true;
                        if let Some(items) = cards {
                            for (i_idx, it) in items.iter().enumerate() {
                                let label = it
                                    .get("text")
                                    .or_else(|| it.get("label"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let expected = it
                                    .get("categoryId")
                                    .or_else(|| it.get("category"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.strong(label);
                                    for (cid, clbl) in &cats {
                                        let picked = state
                                            .classification_picks
                                            .get(&(b_idx, i_idx))
                                            .map(String::as_str)
                                            == Some(cid.as_str());
                                        if ui.selectable_label(picked, clbl).clicked() {
                                            state
                                                .classification_picks
                                                .insert((b_idx, i_idx), cid.clone());
                                        }
                                    }
                                    if let Some(cur) =
                                        state.classification_picks.get(&(b_idx, i_idx))
                                    {
                                        if cur == expected {
                                            ui.colored_label(SUCCESS_GREEN, "✓");
                                        } else {
                                            all_correct = false;
                                            let exp_lbl = cats
                                                .iter()
                                                .find(|(id, _)| id == expected)
                                                .map(|(_, l)| l.as_str())
                                                .unwrap_or(expected);
                                            ui.colored_label(
                                                DANGER_RED,
                                                format!("✕ 应属 {exp_lbl}"),
                                            );
                                        }
                                    } else {
                                        all_correct = false;
                                    }
                                });
                            }
                            if all_correct && !items.is_empty() {
                                if let Some(cn) =
                                    block.get("completionNote").and_then(Value::as_str)
                                {
                                    if !cn.trim().is_empty() {
                                        ui.colored_label(SUCCESS_GREEN, cn);
                                    }
                                }
                            }
                        }
                    }
                    "suffixBuilder" => {
                        let title = block
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("词缀构造");
                        ui.strong(title);
                        if let Some(examples) = block.get("examples").and_then(Value::as_array) {
                            for (ei, ex) in examples.iter().enumerate() {
                                let root = ex.get("root").and_then(Value::as_str).unwrap_or("");
                                let rm =
                                    ex.get("rootMeaning").and_then(Value::as_str).unwrap_or("");
                                ui.label(RichText::new(format!("{root} ({rm})")).strong());
                                let steps = ex
                                    .get("steps")
                                    .and_then(Value::as_array)
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[]);
                                let key = b_idx * 100 + ei;
                                let revealed = *state.suffix_step_reveal.get(&key).unwrap_or(&0);
                                for (s_idx, st) in steps.iter().take(revealed + 1).enumerate() {
                                    let suf = st.get("suffix").and_then(Value::as_str).unwrap_or("");
                                    let res = st.get("result").and_then(Value::as_str).unwrap_or("");
                                    let exp = st
                                        .get("meaning")
                                        .or_else(|| st.get("explanation"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    ui.horizontal(|ui| {
                                        ui.weak(format!("步骤 {}:", s_idx + 1));
                                        ui.colored_label(
                                            BRAND_TEAL,
                                            RichText::new(format!("{suf} → {res}")).strong(),
                                        );
                                        ui.label(exp);
                                    });
                                }
                                if revealed + 1 < steps.len()
                                    && ui.small_button("+ 下一步词缀").clicked()
                                {
                                    state.suffix_step_reveal.insert(key, revealed + 1);
                                }
                            }
                        } else {
                            let stem = block.get("stem").and_then(Value::as_str).unwrap_or("");
                            let meaning = block.get("meaning").and_then(Value::as_str).unwrap_or("");
                            ui.label(format!("{stem} ({meaning})"));
                            let steps = block
                                .get("steps")
                                .and_then(Value::as_array)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let revealed = *state.suffix_step_reveal.get(&b_idx).unwrap_or(&0);
                            for (s_idx, st) in steps.iter().take(revealed + 1).enumerate() {
                                let suf = st.get("suffix").and_then(Value::as_str).unwrap_or("");
                                let res = st.get("result").and_then(Value::as_str).unwrap_or("");
                                let exp = st
                                    .get("meaning")
                                    .or_else(|| st.get("explanation"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.weak(format!("步骤 {}:", s_idx + 1));
                                    ui.colored_label(
                                        BRAND_TEAL,
                                        RichText::new(format!("{suf} → {res}")).strong(),
                                    );
                                    ui.label(exp);
                                });
                            }
                            if revealed + 1 < steps.len() && ui.small_button("+ 下一步词缀").clicked()
                            {
                                state.suffix_step_reveal.insert(b_idx, revealed + 1);
                            }
                        }
                    }
                    "wordOrder" => {
                        let prompt = block
                            .get("title")
                            .or_else(|| block.get("prompt"))
                            .and_then(Value::as_str)
                            .unwrap_or("语序演示");
                        let trans = block.get("translation").and_then(Value::as_str).unwrap_or("");
                        let opt_lbl = block
                            .get("optionalToggleLabel")
                            .and_then(Value::as_str)
                            .unwrap_or("隐藏可省略成分");
                        let hide_opt = state.word_order_hide_optional.entry(b_idx).or_insert(false);
                        ui.horizontal(|ui| {
                            ui.strong(prompt);
                            ui.checkbox(hide_opt, opt_lbl);
                        });
                        if let Some(toks) = block.get("tokens").and_then(Value::as_array) {
                            ui.horizontal_wrapped(|ui| {
                                for tok in toks {
                                    if let Some(s) = tok.as_str() {
                                        ui.label(
                                            RichText::new(format!(" {s} "))
                                                .color(Color32::WHITE)
                                                .background_color(BRAND_TEAL),
                                        );
                                    } else if let Some(to) = tok.as_object() {
                                        let is_opt = to
                                            .get("optional")
                                            .and_then(Value::as_bool)
                                            .unwrap_or(false);
                                        if *hide_opt && is_opt {
                                            continue;
                                        }
                                        let txt = to.get("text").and_then(Value::as_str).unwrap_or("");
                                        let role = to.get("role").and_then(Value::as_str).unwrap_or("");
                                        let meaning =
                                            to.get("meaning").and_then(Value::as_str).unwrap_or("");
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(format!(" {txt} "))
                                                    .color(Color32::WHITE)
                                                    .background_color(if is_opt {
                                                        WARN_AMBER
                                                    } else {
                                                        BRAND_TEAL
                                                    }),
                                            );
                                            if !role.is_empty() || !meaning.is_empty() {
                                                ui.weak(format!("{role} {meaning}").trim());
                                            }
                                        });
                                    }
                                }
                            });
                        }
                        if !trans.is_empty() {
                            ui.weak(format!("译文：{trans}"));
                        }
                        if let Some(note) = block.get("note").and_then(Value::as_str) {
                            if !note.trim().is_empty() {
                                ui.weak(note);
                            }
                        }
                    }
                    _ => {
                        ui.weak(format!("Block [{btype}]"));
                    }
                });
                ui.add_space(6.0);
            }
        }
    });
}

/// Teacher inline authoring flow (Question Cards + Item AI Chip + Word-Selector quick sublesson).
fn show_teacher_inline_author(
    ui: &mut Ui,
    store: &mut CourseStore,
    sid: &str,
    uid: &str,
    lid: &str,
    state: &mut TeacherViewState,
) -> TeacherAction {
    let mut action = TeacherAction::None;
    let before = store.bundle.clone();

    // Default word-picker checkboxes enabled on first open
    if !state.word_picker_gen_show_word
        && !state.word_picker_gen_mcq
        && !state.word_picker_gen_fill_blank
        && !state.word_picker_gen_type_word
    {
        state.word_picker_gen_show_word = true;
        state.word_picker_gen_mcq = true;
    }

    ui.horizontal_wrapped(|ui| {
        if ui.button("选词一键生成练习题组").clicked() {
            state.word_picker_open = !state.word_picker_open;
        }
        egui::ComboBox::from_id_salt("teacher_inline_add_type")
            .selected_text(format!(
                "{} ({})",
                state.inline_add_type.label(),
                state.inline_add_type.as_str()
            ))
            .width(180.0)
            .show_ui(ui, |ui| {
                for it in InteractionType::ALL {
                    ui.selectable_value(
                        &mut state.inline_add_type,
                        *it,
                        format!("{} ({})", it.label(), it.as_str()),
                    );
                }
            });
        if ui.button("+ 追加一题").clicked() {
            if let Some(lesson) = find_lesson_mut(store, sid, uid, lid) {
                if let Some(items) = first_writable_items_mut(lesson) {
                    items.push(state.inline_add_type.default_item_json());
                }
            }
        }
        let tpl_now = find_lesson(store, sid, uid, lid)
            .map(Lesson::template_type)
            .unwrap_or(TemplateType::Legacy);
        if matches!(
            tpl_now,
            TemplateType::Intro | TemplateType::Practice | TemplateType::Review
        ) && ui.button("+ 新增教学环节").clicked()
        {
            if let Some(lesson) = find_lesson_mut(store, sid, uid, lid) {
                let subs = lesson
                    .content
                    .entry("subLessons".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(arr) = subs.as_array_mut() {
                    let n = arr.len() + 1;
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("sl"),
                        "name": format!("教学环节 {n}"),
                        "stages": [{
                            "id": CourseBundle::next_short_id("st"),
                            "name": "练习步骤 1",
                            "items": []
                        }]
                    }));
                }
            }
        }
        if tpl_now.prefers_blueprint() {
            ui.toggle_value(
                &mut state.show_template_blueprint_inline,
                format!("🧩 {} 模板专用编辑", tpl_now.label()),
            );
        }
        ui.toggle_value(&mut state.show_technical_fields, "⚙ 技术字段");
        ui.weak("支持完整 17 题型原地编辑、教学环节管理、选词生成与单题 AI 改写芯片。");
    });

    ui.horizontal(|ui| {
        ui.weak("自由指令 AI 改写 (Inline Rewrite):");
        ui.add(
            TextEdit::singleline(&mut state.freeform_ai_instruction)
                .hint_text("输入自定义要求（如：换成旅行对话场景 / 降低语法难度）...")
                .desired_width(320.0),
        );
        if ui
            .add_enabled(
                !state.freeform_ai_instruction.trim().is_empty(),
                egui::Button::new("✨ 改写当前题"),
            )
            .clicked()
        {
            action = TeacherAction::RequestItemAiRewrite {
                section_id: sid.to_string(),
                unit_id: uid.to_string(),
                lesson_id: lid.to_string(),
                item_index: state.item_index,
                instruction: state.freeform_ai_instruction.trim().to_string(),
            };
        }
    });

    if state.word_picker_open {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("题型组合:");
                ui.checkbox(&mut state.word_picker_gen_show_word, "展示新词");
                ui.checkbox(&mut state.word_picker_gen_mcq, "选择题");
                ui.checkbox(&mut state.word_picker_gen_fill_blank, "填空题");
                ui.checkbox(&mut state.word_picker_gen_type_word, "拼写题");
                ui.add(
                    TextEdit::singleline(&mut state.word_picker_search)
                        .hint_text("过滤词条...")
                        .desired_width(160.0),
                );
                if ui
                    .add_enabled(
                        !state.word_picker_selected.is_empty(),
                        egui::Button::new(format!(
                            "插入选中 {} 词至本课",
                            state.word_picker_selected.len()
                        )),
                    )
                    .clicked()
                {
                    let chosen: Vec<VocabEntry> = store
                        .bundle
                        .vocab
                        .iter()
                        .filter(|v| state.word_picker_selected.contains(&v.id))
                        .cloned()
                        .collect();
                    let all_trans: Vec<String> = store
                        .bundle
                        .vocab
                        .iter()
                        .map(|v| v.translation.clone())
                        .collect();
                    if let Some(lesson) = find_lesson_mut(store, sid, uid, lid) {
                        if let Some(items) = first_writable_items_mut(lesson) {
                            for w in &chosen {
                                if state.word_picker_gen_show_word {
                                    items.push(json!({
                                        "id": CourseBundle::next_short_id("sw"),
                                        "runtimeType": "showWord",
                                        "wordId": w.id
                                    }));
                                }
                                if state.word_picker_gen_mcq {
                                    let mut raw_opts = vec![w.translation.clone()];
                                    for d in &all_trans {
                                        if raw_opts.len() >= 4 {
                                            break;
                                        }
                                        if d != &w.translation && !raw_opts.contains(d) {
                                            raw_opts.push(d.clone());
                                        }
                                    }
                                    while raw_opts.len() < 4 {
                                        raw_opts.push(format!("干扰项 {}", raw_opts.len()));
                                    }
                                    let pref = items.len() % raw_opts.len();
                                    let (opts, cidx) = arrange_choice(&raw_opts, 0, &w.id, pref)
                                        .unwrap_or((raw_opts, 0));
                                    items.push(json!({
                                        "id": CourseBundle::next_short_id("mc"),
                                        "runtimeType": "multipleChoice",
                                        "prompt": format!("「{}」的中文意思是？", w.term),
                                        "options": opts,
                                        "correctIndex": cidx
                                    }));
                                }
                                if state.word_picker_gen_fill_blank {
                                    items.push(json!({
                                        "id": CourseBundle::next_short_id("fb"),
                                        "runtimeType": "fillBlank",
                                        "sentence": format!("___! （{}）", w.translation),
                                        "answer": w.term,
                                        "choices": [w.term]
                                    }));
                                }
                                if state.word_picker_gen_type_word {
                                    let audio = w
                                        .extra
                                        .get("audioAsset")
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.trim().is_empty())
                                        .unwrap_or(w.id.as_str());
                                    items.push(json!({
                                        "id": CourseBundle::next_short_id("tw"),
                                        "runtimeType": "typeTheWord",
                                        "audioAsset": audio,
                                        "expected": w.term,
                                        "prompt": format!("请拼写「{}」", w.translation)
                                    }));
                                }
                            }
                        }
                    }
                    state.word_picker_selected.clear();
                    state.word_picker_open = false;
                }
            });
            let q = state.word_picker_search.trim().to_lowercase();
            ScrollArea::vertical()
                .id_salt("teacher_word_picker_scroll")
                .max_height(140.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for v in store.bundle.vocab.iter().take(120) {
                            if !q.is_empty()
                                && !v.term.to_lowercase().contains(&q)
                                && !v.translation.to_lowercase().contains(&q)
                            {
                                continue;
                            }
                            let mut checked = state.word_picker_selected.contains(&v.id);
                            if ui
                                .checkbox(&mut checked, format!("{} ({})", v.term, v.translation))
                                .changed()
                            {
                                if checked {
                                    state.word_picker_selected.insert(v.id.clone());
                                } else {
                                    state.word_picker_selected.remove(&v.id);
                                }
                            }
                        }
                    });
                });
        });
    }

    ui.add_space(6.0);
    let vocab_opts: Vec<(String, String)> = store
        .bundle
        .vocab
        .iter()
        .map(|v| (v.id.clone(), format!("{} — {} ({})", v.term, v.translation, v.id)))
        .collect();
    let expr_opts: Vec<(String, String)> = store
        .bundle
        .expressions
        .iter()
        .map(|e| (e.id.clone(), format!("{} — {} ({})", e.term, e.translation, e.id)))
        .collect();
    let grammar_opts: Vec<(String, String)> = store
        .bundle
        .grammar_points
        .iter()
        .map(|g| (g.id.clone(), format!("{} ({})", g.title, g.id)))
        .collect();
    let course_dir = store.course_dir.clone();
    let mut media_err: Option<String> = None;

    if state.show_template_blueprint_inline {
        if let Some(lesson) = find_lesson_mut(store, sid, uid, lid) {
            let (_, err) = show_lesson_blueprint(
                ui,
                lesson,
                course_dir.as_deref(),
                &mut state.inline_add_type,
                &vocab_opts,
                &expr_opts,
                &grammar_opts,
            );
            if err.is_some() {
                media_err = err;
            }
        }
        if let Some(err) = media_err {
            state.teacher_vocab_notice = Some((err, true));
        }
        state.record_debounced_undo(store, before);
        return action;
    }

    ScrollArea::vertical()
        .id_salt("teacher_inline_cards")
        .show(ui, |ui| {
            let Some(lesson) = find_lesson_mut(store, sid, uid, lid) else {
                return;
            };
            let mut global_idx = 0usize;
            // Support subLessons (with rename/reorder/delete/add-stage management), stages, & listeningPhases!
            if let Some(subs) = lesson.content.get_mut("subLessons").and_then(Value::as_array_mut) {
                let sl_len = subs.len();
                let mut sl_swap = None;
                let mut sl_rm = None;
                for (sl_i, sl) in subs.iter_mut().enumerate() {
                    let mut sl_name = sl
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("教学环节")
                        .to_string();
                    ui.horizontal(|ui| {
                        ui.colored_label(BRAND_TEAL, RichText::new(format!("环节 {}", sl_i + 1)).strong());
                        if ui.add(TextEdit::singleline(&mut sl_name).desired_width(180.0)).changed() {
                            if let Some(so) = sl.as_object_mut() {
                                so.insert("name".to_string(), Value::String(sl_name));
                            }
                        }
                        if sl_i > 0 && ui.small_button("↑").clicked() {
                            sl_swap = Some((sl_i - 1, sl_i));
                        }
                        if sl_i + 1 < sl_len && ui.small_button("↓").clicked() {
                            sl_swap = Some((sl_i, sl_i + 1));
                        }
                        if sl_len > 1 && ui.small_button("删环节").clicked() {
                            sl_rm = Some(sl_i);
                        }
                    });
                    if let Some(stages) = sl.get_mut("stages").and_then(Value::as_array_mut) {
                        for (st_i, stage) in stages.iter_mut().enumerate() {
                            if let Some(items) = stage.get_mut("items").and_then(Value::as_array_mut) {
                                render_inline_card_list(
                                    ui,
                                    items,
                                    sid,
                                    uid,
                                    lid,
                                    &format!("sl{sl_i}_st{st_i}"),
                                    &mut global_idx,
                                    &mut action,
                                    &vocab_opts,
                                    &expr_opts,
                                    &grammar_opts,
                                    course_dir.as_deref(),
                                    &mut media_err,
                                    !state.show_technical_fields,
                                    &state.freeform_ai_instruction,
                                );
                            }
                        }
                    }
                }
                if let Some((a, b)) = sl_swap {
                    subs.swap(a, b);
                } else if let Some(i) = sl_rm {
                    subs.remove(i);
                }
            }
            for key in ["stages", "listeningPhases"] {
                if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
                    for (ci, stage) in arr.iter_mut().enumerate() {
                        if let Some(items) = stage.get_mut("items").and_then(Value::as_array_mut) {
                            render_inline_card_list(
                                ui,
                                items,
                                sid,
                                uid,
                                lid,
                                &format!("{key}_{ci}"),
                                &mut global_idx,
                                &mut action,
                                &vocab_opts,
                                &expr_opts,
                                &grammar_opts,
                                course_dir.as_deref(),
                                &mut media_err,
                                !state.show_technical_fields,
                                &state.freeform_ai_instruction,
                            );
                        }
                    }
                }
            }
            if global_idx == 0 {
                ui.weak("本课暂无题项，可点击上方「选词一键生成练习题组」或「+ 追加一题」。");
            }
        });

    if let Some(err) = media_err {
        state.teacher_vocab_notice = Some((err, true));
    }
    state.record_debounced_undo(store, before);
    action
}

#[allow(clippy::too_many_arguments)]
fn render_inline_card_list(
    ui: &mut Ui,
    items: &mut Vec<Value>,
    sid: &str,
    uid: &str,
    lid: &str,
    salt: &str,
    global_idx: &mut usize,
    action: &mut TeacherAction,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    course_dir: Option<&std::path::Path>,
    media_err: &mut Option<String>,
    hide_technical_fields: bool,
    freeform_instruction: &str,
) {
    let len = items.len();
    let mut swap_pair = None;
    let mut rm_idx = None;
    for (local_i, item) in items.iter_mut().enumerate() {
        let idx = *global_idx;
        *global_idx += 1;
        let rt = item
            .get("runtimeType")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let cur_it = InteractionType::from_str_opt(&rt);
        let rt_label = cur_it.map(|t| t.label()).unwrap_or(&rt);
        let mut new_rt: Option<InteractionType> = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(
                    BRAND_TEAL,
                    RichText::new(format!("#{} [{rt_label}]", idx + 1)).strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("删").clicked() {
                        rm_idx = Some(local_i);
                    }
                    if local_i + 1 < len && ui.small_button("↓").clicked() {
                        swap_pair = Some((local_i, local_i + 1));
                    }
                    if local_i > 0 && ui.small_button("↑").clicked() {
                        swap_pair = Some((local_i - 1, local_i));
                    }
                    ui.menu_button("AI 改写芯片", |ui| {
                        if ui.button("🔊 直接转为听力辨音题 (零 AI)").clicked() {
                            new_rt = Some(InteractionType::ListenAndPick);
                            ui.close_menu();
                        }
                        ui.separator();
                        for (label, instr) in [
                            ("改写更自然", "保持考点不变，把题干和表达改写得更自然地道"),
                            ("生成一道相似题", "基于该题考点改写为一道难度相当的新题"),
                            ("强化干扰项", "优化错误选项使其更具教学区分度与合理性"),
                            ("AI 改写为听力辨音题", "保留核心句意，转为 listenAndPick 听力选择题"),
                        ] {
                            if ui.button(label).clicked() {
                                *action = TeacherAction::RequestItemAiRewrite {
                                    section_id: sid.to_string(),
                                    unit_id: uid.to_string(),
                                    lesson_id: lid.to_string(),
                                    item_index: idx,
                                    instruction: instr.to_string(),
                                };
                                ui.close_menu();
                            }
                        }
                        if !freeform_instruction.trim().is_empty() {
                            ui.separator();
                            if ui.button("✨ 按上方自由指令改写此题").clicked() {
                                *action = TeacherAction::RequestItemAiRewrite {
                                    section_id: sid.to_string(),
                                    unit_id: uid.to_string(),
                                    lesson_id: lid.to_string(),
                                    item_index: idx,
                                    instruction: freeform_instruction.trim().to_string(),
                                };
                                ui.close_menu();
                            }
                        }
                    });
                });
            });
            let _ = crate::views::editor::show_interaction_item_editor_simplified(
                ui,
                item,
                vocab_opts,
                expr_opts,
                grammar_opts,
                &format!("tcard_{salt}_{local_i}"),
                course_dir,
                media_err,
                hide_technical_fields,
            );
        });
        if let Some(target_rt) = new_rt {
            *item = switch_runtime_type(item, target_rt);
        }
        ui.add_space(4.0);
    }
    if let Some((a, b)) = swap_pair {
        items.swap(a, b);
    } else if let Some(i) = rm_idx {
        items.remove(i);
    }
}

fn first_writable_items_mut(lesson: &mut Lesson) -> Option<&mut Vec<Value>> {
    if lesson.content.contains_key("subLessons") {
        let subs = lesson.content.get_mut("subLessons")?.as_array_mut()?;
        if subs.is_empty() {
            subs.push(json!({
                "id": CourseBundle::next_short_id("sl"),
                "name": "小课 1",
                "stages": [{ "id": CourseBundle::next_short_id("st"), "name": "练习", "items": [] }]
            }));
        }
        let stages = subs[0]
            .as_object_mut()?
            .entry("stages".to_string())
            .or_insert_with(|| json!([{ "id": CourseBundle::next_short_id("st"), "name": "练习", "items": [] }]))
            .as_array_mut()?;
        if stages.is_empty() {
            stages.push(json!({ "id": CourseBundle::next_short_id("st"), "name": "练习", "items": [] }));
        }
        return stages[0]
            .as_object_mut()?
            .entry("items".to_string())
            .or_insert_with(|| json!([]))
            .as_array_mut();
    }
    let stages = lesson
        .content
        .entry("stages".to_string())
        .or_insert_with(|| json!([{ "id": CourseBundle::next_short_id("st"), "name": "练习", "items": [] }]))
        .as_array_mut()?;
    if stages.is_empty() {
        stages.push(json!({ "id": CourseBundle::next_short_id("st"), "name": "练习", "items": [] }));
    }
    stages[0]
        .as_object_mut()?
        .entry("items".to_string())
        .or_insert_with(|| json!([]))
        .as_array_mut()
}

/// Simplified Teacher Vocab Table with Delete (ref-checked) + CSV Import/Export.
fn show_teacher_vocab_table(ui: &mut Ui, store: &mut CourseStore, state: &mut TeacherViewState) {
    let before = store.bundle.clone();
    ui.horizontal_wrapped(|ui| {
        ui.add(
            TextEdit::singleline(&mut state.teacher_vocab_search)
                .hint_text("搜索词条 / 释义 / 标签...")
                .desired_width(240.0),
        );
        if ui.button("+ 快速新增词条").clicked() {
            store.bundle.vocab.push(VocabEntry {
                id: CourseBundle::next_short_id("w"),
                term: "yeni".to_string(),
                translation: "新的".to_string(),
                pronunciation: None,
                level: Some("A1".to_string()),
                tags: Vec::new(),
                extra: Default::default(),
            });
        }
        if ui.button("导出 CSV").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_file_name("vocab.csv")
                .add_filter("CSV", &["csv"])
                .save_file()
            {
                match export_vocab_csv(&store.bundle.vocab, &path) {
                    Ok(()) => {
                        state.teacher_vocab_notice =
                            Some((format!("已导出至 {}", path.display()), false));
                    }
                    Err(e) => {
                        state.teacher_vocab_notice = Some((format!("导出失败: {e}"), true));
                    }
                }
            }
        }
        if ui.button("导入 CSV").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("CSV", &["csv"])
                .pick_file()
            {
                match import_vocab_csv(&path) {
                    Ok(rows) => {
                        let (merged, touched) =
                            merge_vocab_csv_rows(&store.bundle.vocab, rows, false);
                        store.bundle.vocab = merged;
                        state.teacher_vocab_notice =
                            Some((format!("已合并导入 {touched} 条词汇"), false));
                    }
                    Err(e) => {
                        state.teacher_vocab_notice = Some((format!("导入失败: {e}"), true));
                    }
                }
            }
        }
        ui.weak(format!("共 {} 条词汇", store.bundle.vocab.len()));
    });
    if let Some((ref msg, is_err)) = state.teacher_vocab_notice {
        ui.colored_label(if is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
    }
    ui.separator();

    let mut delete_idx: Option<usize> = None;
    let q = state.teacher_vocab_search.trim().to_lowercase();
    ScrollArea::vertical()
        .id_salt("teacher_vocab_scroll")
        .show(ui, |ui| {
            egui::Grid::new("teacher_vocab_grid")
                .striped(true)
                .num_columns(6)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("ID");
                    ui.strong("词条");
                    ui.strong("中文释义");
                    ui.strong("读音");
                    ui.strong("标签 (tags)");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, v) in store.bundle.vocab.iter_mut().enumerate() {
                        let tags_str = v.tags.join(", ");
                        if !q.is_empty()
                            && !v.term.to_lowercase().contains(&q)
                            && !v.translation.to_lowercase().contains(&q)
                            && !tags_str.to_lowercase().contains(&q)
                        {
                            continue;
                        }
                        ui.monospace(&v.id);
                        ui.add(TextEdit::singleline(&mut v.term).desired_width(140.0));
                        ui.add(TextEdit::singleline(&mut v.translation).desired_width(160.0));
                        let mut pron = v.pronunciation.clone().unwrap_or_default();
                        if ui.add(TextEdit::singleline(&mut pron).desired_width(110.0)).changed() {
                            v.pronunciation = if pron.trim().is_empty() {
                                None
                            } else {
                                Some(pron)
                            };
                        }
                        let mut tags_edit = tags_str;
                        if ui.add(TextEdit::singleline(&mut tags_edit).desired_width(140.0)).changed() {
                            v.tags = tags_edit
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                        }
                        if ui.small_button("删").clicked() {
                            delete_idx = Some(idx);
                        }
                        ui.end_row();
                    }
                });
        });

    if let Some(idx) = delete_idx {
        let id = store.bundle.vocab[idx].id.clone();
        let refs = store.bundle.find_resource_references(ResourceKind::Vocab, &id);
        if !refs.is_empty() {
            state.teacher_vocab_notice = Some((
                format!("词汇 `{id}` 仍被 {} 处引用，请在「资源库」使用替换引用向导删除", refs.len()),
                true,
            ));
        } else {
            store.bundle.vocab.remove(idx);
            state.teacher_vocab_notice = Some((format!("已删除词汇 `{id}`"), false));
        }
    }

    state.record_debounced_undo(store, before);
}

fn show_pick_lesson_context_prompt(ui: &mut Ui, store: &CourseStore, selected: &mut SelectedNode) {
    match selected.clone() {
        SelectedNode::Unit { section_id, unit_id } => {
            if let Some(unit) = store
                .bundle
                .sections
                .iter()
                .find(|s| s.id == section_id)
                .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
            {
                ui.strong(format!("当前选中单元「{}」— 请选择以下课时进入教师模式：", unit.name));
                ui.add_space(6.0);
                for l in &unit.lessons {
                    if ui.button(format!("{} ({})", l.name, l.template_type().label())).clicked() {
                        *selected = SelectedNode::Lesson {
                            section_id: section_id.clone(),
                            unit_id: unit_id.clone(),
                            lesson_id: l.id.clone(),
                        };
                    }
                }
                return;
            }
        }
        SelectedNode::Section(sec_id) => {
            if let Some(sec) = store.bundle.sections.iter().find(|s| s.id == sec_id) {
                ui.strong(format!("当前选中章节「{}」— 请从下表或顶部下拉框选择课时：", sec.name));
                ui.add_space(6.0);
                ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                    for u in &sec.units {
                        ui.weak(&u.name);
                        ui.horizontal_wrapped(|ui| {
                            for l in &u.lessons {
                                if ui.small_button(&l.name).clicked() {
                                    *selected = SelectedNode::Lesson {
                                        section_id: sec.id.clone(),
                                        unit_id: u.id.clone(),
                                        lesson_id: l.id.clone(),
                                    };
                                }
                            }
                        });
                    }
                });
                return;
            }
        }
        _ => {}
    }
    ui.weak("请在左侧课程树或顶部下拉框选择一节课时进入试做/内联出题。");
}

fn collect_review_pool_from_store(
    store: &CourseStore,
    cur_sec_id: &str,
    cur_unit_id: &str,
    rp: &Value,
) -> Vec<Value> {
    let inc_units: BTreeSet<&str> = rp
        .get("includeUnitIds")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let inc_lessons: BTreeSet<&str> = rp
        .get("includeLessonIds")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut pool = Vec::new();
    for s in &store.bundle.sections {
        if s.id != cur_sec_id && inc_units.is_empty() && inc_lessons.is_empty() {
            continue;
        }
        for u in &s.units {
            let unit_ok = if !inc_units.is_empty() {
                inc_units.contains(u.id.as_str())
            } else if !inc_lessons.is_empty() {
                true
            } else {
                u.id == cur_unit_id
            };
            if !unit_ok {
                continue;
            }
            for l in &u.lessons {
                if !inc_lessons.is_empty() && !inc_lessons.contains(l.id.as_str()) {
                    continue;
                }
                for it in iter_lesson_interactions(l) {
                    pool.push(it.clone());
                }
            }
        }
    }
    pool
}

fn find_lesson<'a>(
    store: &'a CourseStore,
    sid: &str,
    uid: &str,
    lid: &str,
) -> Option<&'a Lesson> {
    store
        .bundle
        .sections
        .iter()
        .find(|s| s.id == sid)
        .and_then(|s| s.units.iter().find(|u| u.id == uid))
        .and_then(|u| u.lessons.iter().find(|l| l.id == lid))
}

fn find_lesson_mut<'a>(
    store: &'a mut CourseStore,
    sid: &str,
    uid: &str,
    lid: &str,
) -> Option<&'a mut Lesson> {
    store
        .bundle
        .sections
        .iter_mut()
        .find(|s| s.id == sid)
        .and_then(|s| s.units.iter_mut().find(|u| u.id == uid))
        .and_then(|u| u.lessons.iter_mut().find(|l| l.id == lid))
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}
