//! Complete Teacher Mode:
//! 1. High-fidelity Learner Tryout Preview (all 17 interaction types + 5 interactive GuideBlocks
//!    + local audio playback + raster/SVG image preview + Turkish special-char bar + wrong-answer AI hint)
//! 2. Inline Teacher Authoring Flow (question cards + item-level AI chip + word-selector quick lesson generator)
//! 3. Teacher Simplified Vocab Table
//!
//! Mirrors `retired-python-gui/src/teacher/*`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use egui::{RichText, ScrollArea, TextEdit, Ui, Vec2};
use serde_json::{json, Value};
use turna_course_core::{
    arrange_choice, export_vocab_csv, import_vocab_csv, iter_lesson_interactions,
    matches_course_answer, merge_vocab_csv_rows, sample_review_pool, score_read_aloud,
    switch_runtime_type, CourseBundle, CourseStore, InteractionType, Lesson, ResourceKind,
    TemplateType, VocabEntry,
};

use crate::icons::Icon;
use crate::media_player::{show_audio_preview_bar_for_lang, show_image_preview_for_lang};
use crate::theme::{
    interaction_category_color, palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER,
};
use crate::ui_kit::{
    accent_card, clamped_field_width, clamped_width, icon_only_button, inset_panel, pane_header,
    progress_bar_styled, responsive_action_row, secondary_button, segmented_tabs, soft_badge,
    stat_pill, surface_card,
};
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

enum PendingTeacherUndo {
    Lesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        before: Lesson,
        prev_rev: u64,
    },
    VocabRow {
        idx: usize,
        before: VocabEntry,
        prev_rev: u64,
    },
}

fn has_edit_input_events(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|ev| {
            matches!(
                ev,
                egui::Event::Text(_)
                    | egui::Event::Key { .. }
                    | egui::Event::Paste(_)
                    | egui::Event::Cut
                    | egui::Event::PointerButton { .. }
            )
        })
    })
}

fn teacher_vocab_haystack(v: &VocabEntry) -> String {
    let mut s = String::with_capacity(v.term.len() + v.translation.len() + 24);
    s.push_str(&v.term);
    s.push('\n');
    s.push_str(&v.translation);
    for t in &v.tags {
        s.push('\n');
        s.push_str(t);
    }
    s.to_lowercase()
}

struct CachedLessonChoice {
    section_id: String,
    unit_id: String,
    lesson_id: String,
    label: String,
    search_low: String,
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
    undo_pending: Option<PendingTeacherUndo>,
    undo_last_touch: Option<Instant>,
    inline_lesson_base: Option<(String, String, String, u64, Lesson)>,
    // Resource options & O(1) lookup maps keyed by store.resources_revision()
    opts_cache_rev: Option<u64>,
    cached_vocab_opts: Vec<(String, String)>,
    cached_expr_opts: Vec<(String, String)>,
    cached_grammar_opts: Vec<(String, String)>,
    vocab_id_index: HashMap<String, usize>,
    expr_id_index: HashMap<String, usize>,
    grammar_id_index: HashMap<String, usize>,
    // Pre-lowercased vocab search haystacks & cached filters (teacher vocab table + word picker)
    vocab_haystacks_rev: Option<u64>,
    vocab_haystacks: Vec<String>,
    cached_vocab_filter: Option<(u64, String, Vec<usize>)>,
    word_picker_filter_cache: Option<(u64, String, Vec<usize>)>,
    // Searchable virtualized lesson picker cache keyed by store.structure_revision()
    lesson_picker_search: String,
    lesson_choices_rev: Option<u64>,
    cached_lesson_choices: Vec<CachedLessonChoice>,
    lesson_picker_filtered: Option<(u64, String, Vec<usize>)>,
    // Tryout items + dialogue char info + interactionId index cache keyed by content_revision()
    cached_tryout_key: Option<(u64, String, u64)>,
    cached_tryout_items: Vec<Value>,
    cached_tryout_id_map: HashMap<String, usize>,
    cached_dialogue_chars: HashMap<String, (String, Option<String>)>,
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
            undo_pending: None,
            undo_last_touch: None,
            inline_lesson_base: None,
            opts_cache_rev: None,
            cached_vocab_opts: Vec::new(),
            cached_expr_opts: Vec::new(),
            cached_grammar_opts: Vec::new(),
            vocab_id_index: HashMap::new(),
            expr_id_index: HashMap::new(),
            grammar_id_index: HashMap::new(),
            vocab_haystacks_rev: None,
            vocab_haystacks: Vec::new(),
            cached_vocab_filter: None,
            word_picker_filter_cache: None,
            lesson_picker_search: String::new(),
            lesson_choices_rev: None,
            cached_lesson_choices: Vec::new(),
            lesson_picker_filtered: None,
            cached_tryout_key: None,
            cached_tryout_items: Vec::new(),
            cached_tryout_id_map: HashMap::new(),
            cached_dialogue_chars: HashMap::new(),
        }
    }
}

impl TeacherViewState {
    pub fn reset_for_course_switch(&mut self) {
        self.current_lesson_id.clear();
        self.reset_lesson("");
        self.word_picker_selected.clear();
        self.teacher_vocab_notice = None;
        self.undo_pending = None;
        self.undo_last_touch = None;
        self.inline_lesson_base = None;
        self.opts_cache_rev = None;
        self.cached_vocab_opts.clear();
        self.cached_expr_opts.clear();
        self.cached_grammar_opts.clear();
        self.vocab_id_index.clear();
        self.expr_id_index.clear();
        self.grammar_id_index.clear();
        self.vocab_haystacks_rev = None;
        self.vocab_haystacks.clear();
        self.cached_vocab_filter = None;
        self.word_picker_filter_cache = None;
        self.lesson_picker_search.clear();
        self.lesson_choices_rev = None;
        self.cached_lesson_choices.clear();
        self.lesson_picker_filtered = None;
        self.cached_tryout_key = None;
        self.cached_tryout_items.clear();
        self.cached_tryout_id_map.clear();
        self.cached_dialogue_chars.clear();
    }

    pub fn flush_pending_undo(&mut self, store: &mut CourseStore) {
        self.undo_last_touch = None;
        if let Some(pending) = self.undo_pending.take() {
            match pending {
                PendingTeacherUndo::Lesson {
                    section_id,
                    unit_id,
                    lesson_id,
                    before,
                    prev_rev,
                } => {
                    store.push_lesson_undo(section_id, unit_id, lesson_id, before, Some(prev_rev));
                }
                PendingTeacherUndo::VocabRow {
                    idx,
                    before,
                    prev_rev,
                } => {
                    store.push_vocab_row_undo(idx, before, Some(prev_rev));
                }
            }
        }
    }

    fn flush_debounced_undo_if_idle(&mut self, store: &mut CourseStore) {
        if let Some(last) = self.undo_last_touch {
            if last.elapsed() >= Duration::from_millis(800) {
                self.flush_pending_undo(store);
            }
        }
    }

    fn ensure_resource_opts(&mut self, store: &CourseStore) {
        let rev = store.resources_revision();
        if self.opts_cache_rev == Some(rev) {
            return;
        }
        self.cached_vocab_opts = store
            .bundle
            .vocab
            .iter()
            .map(|v| (v.id.clone(), format!("{} — {} ({})", v.term, v.translation, v.id)))
            .collect();
        self.cached_expr_opts = store
            .bundle
            .expressions
            .iter()
            .map(|e| (e.id.clone(), format!("{} — {} ({})", e.term, e.translation, e.id)))
            .collect();
        self.cached_grammar_opts = store
            .bundle
            .grammar_points
            .iter()
            .map(|g| (g.id.clone(), format!("{} ({})", g.title, g.id)))
            .collect();
        self.vocab_id_index = store
            .bundle
            .vocab
            .iter()
            .enumerate()
            .map(|(i, v)| (v.id.clone(), i))
            .collect();
        self.expr_id_index = store
            .bundle
            .expressions
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.clone(), i))
            .collect();
        self.grammar_id_index = store
            .bundle
            .grammar_points
            .iter()
            .enumerate()
            .map(|(i, g)| (g.id.clone(), i))
            .collect();
        self.opts_cache_rev = Some(rev);
    }

    fn ensure_vocab_haystacks(&mut self, store: &CourseStore) {
        let rev = store.resources_revision();
        if self.vocab_haystacks_rev == Some(rev)
            && self.vocab_haystacks.len() == store.bundle.vocab.len()
        {
            return;
        }
        self.vocab_haystacks = store
            .bundle
            .vocab
            .iter()
            .map(teacher_vocab_haystack)
            .collect();
        self.vocab_haystacks_rev = Some(rev);
    }

    fn ensure_vocab_filter(&mut self, store: &CourseStore, query: &str) {
        let rev = store.resources_revision();
        if let Some((c_rev, ref c_q, _)) = self.cached_vocab_filter {
            if c_rev == rev && c_q == query {
                return;
            }
        }
        let indices: Vec<usize> = if query.is_empty() {
            (0..store.bundle.vocab.len()).collect()
        } else {
            self.ensure_vocab_haystacks(store);
            self.vocab_haystacks
                .iter()
                .enumerate()
                .filter_map(|(i, hay)| hay.contains(query).then_some(i))
                .collect()
        };
        self.cached_vocab_filter = Some((rev, query.to_string(), indices));
    }

    fn ensure_word_picker_filter(&mut self, store: &CourseStore) {
        let rev = store.resources_revision();
        if let Some((c_rev, ref c_raw, _)) = self.word_picker_filter_cache {
            if c_rev == rev && c_raw == &self.word_picker_search {
                return;
            }
        }
        let q = self.word_picker_search.trim().to_lowercase();
        let indices: Vec<usize> = if q.is_empty() {
            (0..store.bundle.vocab.len()).collect()
        } else {
            self.ensure_vocab_haystacks(store);
            self.vocab_haystacks
                .iter()
                .enumerate()
                .filter_map(|(i, hay)| hay.contains(&q).then_some(i))
                .collect()
        };
        self.word_picker_filter_cache = Some((rev, self.word_picker_search.clone(), indices));
    }

    fn ensure_lesson_picker_choices(&mut self, store: &CourseStore) {
        let srev = store.structure_revision();
        if self.lesson_choices_rev != Some(srev) {
            let mut choices = Vec::new();
            for s in &store.bundle.sections {
                for u in &s.units {
                    for l in &u.lessons {
                        let label = format!("{} / {} / {}", s.name, u.name, l.name);
                        let search_low = format!("{label} {}", l.id).to_lowercase();
                        choices.push(CachedLessonChoice {
                            section_id: s.id.clone(),
                            unit_id: u.id.clone(),
                            lesson_id: l.id.clone(),
                            label,
                            search_low,
                        });
                    }
                }
            }
            self.cached_lesson_choices = choices;
            self.lesson_choices_rev = Some(srev);
            self.lesson_picker_filtered = None;
        }
        if let Some((f_rev, ref f_raw, _)) = self.lesson_picker_filtered {
            if f_rev == srev && f_raw == &self.lesson_picker_search {
                return;
            }
        }
        let q = self.lesson_picker_search.trim().to_lowercase();
        let filtered: Vec<usize> = if q.is_empty() {
            (0..self.cached_lesson_choices.len()).collect()
        } else {
            self.cached_lesson_choices
                .iter()
                .enumerate()
                .filter_map(|(i, c)| c.search_low.contains(&q).then_some(i))
                .collect()
        };
        self.lesson_picker_filtered = Some((srev, self.lesson_picker_search.clone(), filtered));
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
    let is_dark = p.bg.r() < 128;
    pane_header(
        ui,
        p.domain_teacher,
        Icon::GraduationCap,
        "教师工作台",
        Some("课堂沉浸试做、内联出题与词库核对"),
        |ui| {
            if state.sub_mode == TeacherSubMode::Tryout
                && !cur_lesson_id.is_empty()
                && secondary_button(ui, Some(Icon::RefreshCw), "重新试做").clicked()
            {
                state.reset_lesson(&cur_lesson_id);
            }

            if state.sub_mode != TeacherSubMode::VocabTable {
                let cur_label = resolved_ids
                    .as_ref()
                    .and_then(|(sid, uid, lid)| find_lesson(store, sid, uid, lid))
                    .map(|l| format!("{} ({}) ▾", l.name, l.template_type().label()))
                    .unwrap_or_else(|| "请选择课时 ▾".to_string());
                ui.menu_button(cur_label, |ui| {
                    ui.set_min_width(300.0);
                    ui.add(
                        TextEdit::singleline(&mut state.lesson_picker_search)
                            .hint_text("搜索章节 / 单元 / 课时...")
                            .desired_width(280.0),
                    );
                    state.ensure_lesson_picker_choices(store);
                    let total_choices = state
                        .lesson_picker_filtered
                        .as_ref()
                        .map(|(_, _, v)| v.len())
                        .unwrap_or(0);
                    ui.add_space(4.0);
                    ScrollArea::vertical()
                        .id_salt("teacher_lesson_picker_scroll")
                        .max_height(280.0)
                        .show_rows(ui, 22.0, total_choices, |ui, range| {
                            let Some((_, _, ref filtered)) = state.lesson_picker_filtered else {
                                return;
                            };
                            for row_i in range {
                                let c_idx = filtered[row_i];
                                let Some(ch) = state.cached_lesson_choices.get(c_idx) else {
                                    continue;
                                };
                                ui.push_id(c_idx, |ui| {
                                    let is_cur = cur_lesson_id == ch.lesson_id;
                                    if ui.selectable_label(is_cur, &ch.label).clicked() {
                                        next_selected = Some(SelectedNode::Lesson {
                                            section_id: ch.section_id.clone(),
                                            unit_id: ch.unit_id.clone(),
                                            lesson_id: ch.lesson_id.clone(),
                                        });
                                        ui.close_menu();
                                    }
                                });
                            }
                        });
                });
            }

            segmented_tabs(
                ui,
                &mut state.sub_mode,
                &[
                    (TeacherSubMode::Tryout, Some(Icon::Play), "试做预览"),
                    (TeacherSubMode::InlineAuthor, Some(Icon::Pencil), "内联出题"),
                    (TeacherSubMode::VocabTable, Some(Icon::BookOpen), "教师词库"),
                ],
            );
        },
    );
    if let Some(ns) = next_selected {
        state.flush_pending_undo(store);
        *selected = ns;
    }
    ui.add_space(6.0);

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

    if state.current_lesson_id != lid {
        state.flush_pending_undo(store);
        state.reset_lesson(&lid);
    }

    let Some(lesson) = find_lesson(store, &sid, &uid, &lid) else {
        return action;
    };

    let course_dir = store.course_dir.clone();
    let lang = store.bundle.index.language.clone();

    // 1. Guide pages interactive preview (with all 5 canonical & legacy GuideBlock types)
    if let Some(pages) = lesson.content.get("pages").and_then(Value::as_array) {
        if !pages.is_empty() {
            show_interactive_guide_preview(ui, pages, state);
            return action;
        }
    }

    // Build / cache item list, interactionId index, & dialogue character info
    let content_rev = store.content_revision();
    let tryout_cache_hit = matches!(
        &state.cached_tryout_key,
        Some((cr, cl, cs)) if *cr == content_rev && cl == &lid && *cs == state.review_pool_seed
    );
    if !tryout_cache_hit {
        let raw_items: Vec<Value> = iter_lesson_interactions(lesson)
            .into_iter()
            .cloned()
            .collect();
        state.cached_tryout_items = if let Some(rp) = lesson.content.get("reviewPolicy") {
            let pool = if !raw_items.is_empty() {
                raw_items
            } else {
                collect_review_pool_from_store(store, &sid, &uid, rp)
            };
            sample_review_pool(&pool, Some(rp), Some(state.review_pool_seed))
        } else {
            raw_items
        };
        state.cached_tryout_id_map.clear();
        for (i, it) in state.cached_tryout_items.iter().enumerate() {
            if let Some(id) = it.get("id").and_then(Value::as_str) {
                state.cached_tryout_id_map.insert(id.to_string(), i);
            }
        }
        state.cached_dialogue_chars.clear();
        if let Some(chars) = lesson
            .content
            .get("dialogueScene")
            .and_then(|s| s.get("characters"))
            .and_then(Value::as_array)
        {
            for c in chars {
                if let (Some(cid), Some(cname)) = (
                    c.get("id").and_then(Value::as_str),
                    c.get("name").and_then(Value::as_str),
                ) {
                    state.cached_dialogue_chars.insert(
                        cid.to_string(),
                        (
                            cname.to_string(),
                            c.get("imageAsset").and_then(Value::as_str).map(str::to_string),
                        ),
                    );
                }
            }
        }
        state.cached_tryout_key = Some((content_rev, lid.clone(), state.review_pool_seed));
    }
    state.ensure_resource_opts(store);
    let sampled_items_len = state.cached_tryout_items.len();

    if lesson.content.contains_key("reviewPolicy") {
        ui.horizontal(|ui| {
            ui.colored_label(
                BRAND_TEAL,
                format!("复习加权抽题池：已抽 {} 题 (seed={})", sampled_items_len, state.review_pool_seed),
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
        surface_card(ui, |ui| {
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
        });
        ui.add_space(6.0);
    }

    // 3. Dialogue scene header (character avatars + interleaved interactive turn links)
    if let Some(scene) = lesson.content.get("dialogueScene") {
        let title = scene.get("title").and_then(Value::as_str).unwrap_or("情景对话");
        let mut jump_to_item: Option<usize> = None;
        surface_card(ui, |ui| {
            egui::CollapsingHeader::new(format!("情景对话：{title}"))
                .default_open(true)
                .show(ui, |ui| {
                    if let Some(turns) = scene.get("turns").and_then(Value::as_array) {
                        for t in turns {
                            let spk_id = t.get("speakerId").and_then(Value::as_str).unwrap_or("");
                            let (spk, avatar) = state
                                .cached_dialogue_chars
                                .get(spk_id)
                                .map(|(n, av)| (n.as_str(), av.as_deref()))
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
                                soft_badge(ui, spk, p.domain_teacher);
                                if let Some(iid) = t.get("interactionId").and_then(Value::as_str) {
                                    if let Some(&target_idx) = state.cached_tryout_id_map.get(iid) {
                                        let is_cur = state.item_index == target_idx;
                                        if ui
                                            .selectable_label(
                                                is_cur,
                                                format!("[互动回应题 #{}: {iid}]", target_idx + 1),
                                            )
                                            .clicked()
                                        {
                                            jump_to_item = Some(target_idx);
                                        }
                                    } else {
                                        ui.colored_label(
                                            WARN_AMBER,
                                            format!("[未找到互动题: {iid}]"),
                                        );
                                    }
                                } else if let Some(txt) = t.get("text").and_then(Value::as_str) {
                                    ui.label(txt);
                                }
                            });
                        }
                    }
                });
        });
        if let Some(target_idx) = jump_to_item {
            state.item_index = target_idx;
            state.reset_item();
        }
        ui.add_space(6.0);
    }

    // 4. Listening phases header (audio playback + transcript)
    if let Some(phases) = lesson.content.get("listeningPhases").and_then(Value::as_array) {
        if !phases.is_empty() {
            surface_card(ui, |ui| {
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
                                soft_badge(ui, &format!("#{}", idx + 1), p.domain_copilot);
                                ui.strong(pname);
                                if let Some(audio) = ph.get("audioAsset").and_then(Value::as_str) {
                                    show_audio_preview_bar_for_lang(
                                        ui,
                                        course_dir.as_deref(),
                                        &lang,
                                        audio,
                                    );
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
            });
            ui.add_space(6.0);
        }
    }

    if state.cached_tryout_items.is_empty() {
        ui.colored_label(
            WARN_AMBER,
            "该课时为空（无互动题项），可切换至「内联出题」或编辑视图添加题目。",
        );
        return action;
    }

    if state.item_index >= state.cached_tryout_items.len() {
        state.item_index = state.cached_tryout_items.len() - 1;
    }

    let items_len = state.cached_tryout_items.len();
    // Progress header with styled bar + live accuracy stat pill
    let progress = (state.item_index + 1) as f32 / items_len as f32;
    let acc_pct = if state.answered_count == 0 {
        100.0
    } else {
        (state.correct_count as f32 / state.answered_count as f32) * 100.0
    };
    let acc_color = if state.answered_count == 0 {
        p.domain_teacher
    } else if acc_pct >= 80.0 {
        p.success
    } else if acc_pct >= 50.0 {
        p.warn
    } else {
        p.danger
    };
    ui.horizontal_wrapped(|ui| {
        progress_bar_styled(
            ui,
            progress,
            p.domain_teacher,
            &format!("第 {} / {} 题", state.item_index + 1, items_len),
            220.0,
        );
        stat_pill(
            ui,
            acc_color,
            "正确率",
            &format!("{}/{} ({:.0}%)", state.correct_count, state.answered_count, acc_pct),
        );
    });
    ui.add_space(8.0);

    let item_index_val = state.item_index;
    let preview_fix_suggest_enabled = state.preview_fix_suggest_enabled;
    let item = &state.cached_tryout_items[item_index_val];
    let vocab_id_index = &state.vocab_id_index;
    let expr_id_index = &state.expr_id_index;
    let grammar_id_index = &state.grammar_id_index;
    let selected_option = &mut state.selected_option;
    let selected_multi = &mut state.selected_multi;
    let selected_bool = &mut state.selected_bool;
    let reorder_picked = &mut state.reorder_picked;
    let card_flipped = &mut state.card_flipped;
    let show_translate_hints = &mut state.show_translate_hints;
    let typed_answer = &mut state.typed_answer;
    let feedback = &mut state.feedback;
    let correct_count = &mut state.correct_count;
    let answered_count = &mut state.answered_count;
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let item_accent = InteractionType::from_str_opt(rt)
        .map(|it| interaction_category_color(it, is_dark))
        .unwrap_or(p.domain_teacher);

    ScrollArea::vertical()
        .id_salt("teacher_tryout_card_scroll")
        .show(ui, |ui| {
            let card_w = ui.available_width().min(680.0);
            ui.allocate_ui(Vec2::new(card_w, 0.0), |ui| {
                egui::Frame::new()
                    .fill(p.soft_surface(item_accent))
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let label = InteractionType::from_str_opt(rt)
                                .map(|t| t.label())
                                .unwrap_or(rt);
                            soft_badge(ui, label, item_accent);
                            if let Some(id) = item.get("id").and_then(Value::as_str) {
                                ui.label(RichText::new(id).monospace().size(11.0).color(p.text_muted));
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
                        let vocab_entry = vocab_id_index
                            .get(word_id)
                            .and_then(|&i| store.bundle.vocab.get(i));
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
                        let expr_entry = expr_id_index
                            .get(expr_id)
                            .and_then(|&i| store.bundle.expressions.get(i));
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
                        let gp_entry = grammar_id_index
                            .get(gp_id)
                            .and_then(|&i| store.bundle.grammar_points.get(i));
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
                            let chosen = *selected_option == Some(i);
                            if ui.selectable_label(chosen, format!("{}. {opt}", i + 1)).clicked() {
                                *selected_option = Some(i);
                            }
                        }
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let correct_idx = item
                                .get("correctIndex")
                                .and_then(Value::as_u64)
                                .unwrap_or(0) as usize;
                            let ok = *selected_option == Some(correct_idx);
                            *answered_count += 1;
                            if ok {
                                *correct_count += 1;
                                *feedback = Some((true, "回答正确！".to_string()));
                            } else {
                                let right = options.get(correct_idx).copied().unwrap_or("?");
                                *feedback = Some((false, format!("正确答案：{right}")));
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
                            let mut checked = selected_multi.contains(&i);
                            if ui.checkbox(&mut checked, format!("{}. {opt}", i + 1)).changed() {
                                if checked {
                                    selected_multi.insert(i);
                                } else {
                                    selected_multi.remove(&i);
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
                                selected_multi.len()
                            ));
                        }
                        ui.add_space(8.0);
                        if ui.button("✓ 提交多选判定").clicked() {
                            if let Some(mn) = min_sel {
                                if selected_multi.len() < mn {
                                    *feedback = Some((false, format!("请至少选择 {mn} 项")));
                                }
                            }
                            if let Some(mx) = max_sel {
                                if selected_multi.len() > mx {
                                    *feedback = Some((false, format!("最多只能选择 {mx} 项")));
                                }
                            }
                            let bounds_ok = min_sel.is_none_or(|mn| selected_multi.len() >= mn)
                                && max_sel.is_none_or(|mx| selected_multi.len() <= mx);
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
                                let ok = *selected_multi == expected;
                                *answered_count += 1;
                                if ok {
                                    *correct_count += 1;
                                    *feedback = Some((true, "多选完全正确！".to_string()));
                                } else {
                                    let labels: Vec<&str> = expected
                                        .iter()
                                        .filter_map(|i| options.get(*i).copied())
                                        .collect();
                                    *feedback =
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
                            *answered_count += 1;
                            *correct_count += 1;
                            *feedback = Some((true, "已完成聆听".to_string()));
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
                        if !*card_flipped {
                            if ui.button("🔄 翻面查看答案").clicked() {
                                *card_flipped = true;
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
                                    *answered_count += 1;
                                    *correct_count += 1;
                                    *feedback = Some((true, "标记为已掌握".to_string()));
                                }
                                if ui.button("🔁 再来一次 (Again)").clicked() {
                                    *answered_count += 1;
                                    *feedback = Some((false, "标记为需加强记忆".to_string()));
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
                                .selectable_label(*selected_bool == Some(true), "✓ 正确 (True)")
                                .clicked()
                            {
                                *selected_bool = Some(true);
                            }
                            if ui
                                .selectable_label(*selected_bool == Some(false), "✕ 错误 (False)")
                                .clicked()
                            {
                                *selected_bool = Some(false);
                            }
                        });
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let ans = item.get("answer").and_then(Value::as_bool).unwrap_or(true);
                            let ok = *selected_bool == Some(ans);
                            *answered_count += 1;
                            if ok {
                                *correct_count += 1;
                                *feedback = Some((true, "判断正确！".to_string()));
                            } else {
                                *feedback = Some((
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
                                if ui.small_button(if *show_translate_hints { "隐藏提示词" } else { "查看提示词" }).clicked() {
                                    *show_translate_hints = !*show_translate_hints;
                                }
                                if *show_translate_hints {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.weak("点击提示词追加:");
                                        for h in h_list {
                                            if ui.small_button(h).clicked() {
                                                if !typed_answer.is_empty()
                                                    && !typed_answer.ends_with(' ')
                                                {
                                                    typed_answer.push(' ');
                                                }
                                                typed_answer.push_str(h);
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
                                                *typed_answer = opt.to_string();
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
                                    if !*card_flipped {
                                        if ui.small_button("翻面查看答案卡").clicked() {
                                            *card_flipped = true;
                                        }
                                    } else {
                                        ui.colored_label(BRAND_TEAL, format!("看图参考答案：{ans_text}"));
                                    }
                                }
                            }
                        }
                        ui.add_space(6.0);
                        let ans_w = clamped_width(ui, 380.0, 140.0);
                        ui.add(
                            TextEdit::singleline(typed_answer)
                                .hint_text("输入答案（支持土耳其语 İ/ı 大小写与标点容错）...")
                                .desired_width(ans_w),
                        );
                        show_turkish_char_bar(ui, typed_answer);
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
                            let ok = matches_course_answer(typed_answer, canonical, &accepted);
                            *answered_count += 1;
                            if ok {
                                *correct_count += 1;
                                *feedback = Some((true, format!("正确！（标准答案：{canonical}）")));
                            } else {
                                *feedback = Some((false, format!("未匹配，参考答案：{canonical}")));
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
                        let built: String = reorder_picked
                            .iter()
                            .filter_map(|&i| scrambled.get(i).copied())
                            .collect::<Vec<_>>()
                            .join(" ");
                        ui.label(RichText::new(format!("已拼接：{built}")).strong());
                        ui.horizontal_wrapped(|ui| {
                            for (i, tok) in scrambled.iter().enumerate() {
                                let used = reorder_picked.contains(&i);
                                if ui.add_enabled(!used, egui::Button::new(*tok)).clicked() {
                                    reorder_picked.push(i);
                                }
                            }
                            if !reorder_picked.is_empty()
                                && ui.small_button("撤回一词").clicked()
                            {
                                reorder_picked.pop();
                            }
                            if ui.small_button("重置").clicked() {
                                reorder_picked.clear();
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
                            *answered_count += 1;
                            if ok {
                                *correct_count += 1;
                                *feedback = Some((true, "语序完全正确！".to_string()));
                            } else {
                                *feedback = Some((false, format!("参考语序：{expected}")));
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
                        ui.horizontal_wrapped(|ui| {
                            let rw = clamped_field_width(ui, 320.0, 96.0);
                            ui.add(
                                TextEdit::singleline(typed_answer)
                                    .hint_text("输入模拟听写文本（如 merhaba nasilsiniz）...")
                                    .desired_width(rw),
                            );
                            if ui
                                .small_button("填入目标句")
                                .on_hover_text("快速填入目标朗读句以验证 100% 评分")
                                .clicked()
                            {
                                *typed_answer = target.to_string();
                            }
                        });
                        show_turkish_char_bar(ui, typed_answer);
                        ui.add_space(8.0);
                        if ui.button("🎙 评分 (LCS)").clicked() {
                            let score = score_read_aloud(target, typed_answer);
                            *answered_count += 1;
                            if score.passed {
                                *correct_count += 1;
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
                            *feedback = Some((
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

                if let Some((ok, msg)) = feedback.as_ref() {
                    ui.add_space(10.0);
                    let fg = if *ok { p.success } else { p.danger };
                    let fb_icon = if *ok {
                        Icon::CheckCircle
                    } else {
                        Icon::AlertCircle
                    };
                    accent_card(ui, fg, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(fb_icon.widget(15.5, fg));
                            ui.colored_label(fg, RichText::new(msg).strong());
                            if !*ok
                                && preview_fix_suggest_enabled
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
                                    item_index: item_index_val,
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
            .add_enabled(state.item_index + 1 < items_len, egui::Button::new("下一题 ➡"))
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
                            let p_tok = palette(ui.ctx());
                            ui.horizontal_wrapped(|ui| {
                                for tok in toks {
                                    if let Some(s) = tok.as_str() {
                                        soft_badge(ui, s, p_tok.domain_editor);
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
                                            soft_badge(
                                                ui,
                                                txt,
                                                if is_opt {
                                                    p_tok.warn
                                                } else {
                                                    p_tok.domain_editor
                                                },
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
    let rev = store.revision();
    let needs_base_refresh = match &state.inline_lesson_base {
        Some((cs, cu, cl, crev, _)) => cs != sid || cu != uid || cl != lid || *crev != rev,
        None => true,
    };
    if needs_base_refresh {
        state.flush_pending_undo(store);
        let cur_rev = store.revision();
        state.inline_lesson_base = find_lesson(store, sid, uid, lid)
            .cloned()
            .map(|l| (sid.to_string(), uid.to_string(), lid.to_string(), cur_rev, l));
    }
    let has_input_events = has_edit_input_events(ui.ctx());
    let mut explicit_mut = false;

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
                    explicit_mut = true;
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
                    explicit_mut = true;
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

    ui.horizontal_wrapped(|ui| {
        ui.weak("自由指令 AI 改写:");
        let iw = clamped_field_width(ui, 320.0, 120.0);
        ui.add(
            TextEdit::singleline(&mut state.freeform_ai_instruction)
                .hint_text("输入自定义要求（如：换成旅行对话场景 / 降低语法难度）...")
                .desired_width(iw),
        );
        if ui
            .add_enabled(
                !state.freeform_ai_instruction.trim().is_empty(),
                egui::Button::new("改写当前题"),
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
        inset_panel(ui, |ui| {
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
                    explicit_mut = true;
                }
            });
            state.ensure_word_picker_filter(store);
            let wp_total = state
                .word_picker_filter_cache
                .as_ref()
                .map(|(_, _, v)| v.len())
                .unwrap_or(0);
            ScrollArea::vertical()
                .id_salt("teacher_word_picker_scroll")
                .max_height(140.0)
                .show_rows(ui, 22.0, wp_total, |ui, range| {
                    let Some((_, _, ref indices)) = state.word_picker_filter_cache else {
                        return;
                    };
                    for row_i in range {
                        let v_idx = indices[row_i];
                        let Some(v) = store.bundle.vocab.get(v_idx) else {
                            continue;
                        };
                        ui.push_id(v_idx, |ui| {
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
                        });
                    }
                });
        });
    }

    ui.add_space(6.0);
    state.ensure_resource_opts(store);
    let course_dir = store.course_dir.clone();
    let mut media_err: Option<String> = None;

    if state.show_template_blueprint_inline {
        if let Some(lesson) = find_lesson_mut(store, sid, uid, lid) {
            let (bp_changed, err) = show_lesson_blueprint(
                ui,
                lesson,
                course_dir.as_deref(),
                &mut state.inline_add_type,
                &state.cached_vocab_opts,
                &state.cached_expr_opts,
                &state.cached_grammar_opts,
            );
            if bp_changed {
                explicit_mut = true;
            }
            if err.is_some() {
                media_err = err;
            }
        }
        if let Some(err) = media_err {
            state.teacher_vocab_notice = Some((err, true));
        }
        commit_inline_lesson_undo(store, sid, uid, lid, state, explicit_mut || has_input_events);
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
                                explicit_mut = true;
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
                                if render_inline_card_list(
                                    ui,
                                    items,
                                    sid,
                                    uid,
                                    lid,
                                    &format!("sl{sl_i}_st{st_i}"),
                                    &mut global_idx,
                                    &mut action,
                                    &state.cached_vocab_opts,
                                    &state.cached_expr_opts,
                                    &state.cached_grammar_opts,
                                    course_dir.as_deref(),
                                    &mut media_err,
                                    !state.show_technical_fields,
                                    &state.freeform_ai_instruction,
                                ) {
                                    explicit_mut = true;
                                }
                            }
                        }
                    }
                }
                if let Some((a, b)) = sl_swap {
                    subs.swap(a, b);
                    explicit_mut = true;
                } else if let Some(i) = sl_rm {
                    subs.remove(i);
                    explicit_mut = true;
                }
            }
            for key in ["stages", "listeningPhases"] {
                if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
                    for (ci, stage) in arr.iter_mut().enumerate() {
                        if let Some(items) = stage.get_mut("items").and_then(Value::as_array_mut) {
                            if render_inline_card_list(
                                ui,
                                items,
                                sid,
                                uid,
                                lid,
                                &format!("{key}_{ci}"),
                                &mut global_idx,
                                &mut action,
                                &state.cached_vocab_opts,
                                &state.cached_expr_opts,
                                &state.cached_grammar_opts,
                                course_dir.as_deref(),
                                &mut media_err,
                                !state.show_technical_fields,
                                &state.freeform_ai_instruction,
                            ) {
                                explicit_mut = true;
                            }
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
    commit_inline_lesson_undo(store, sid, uid, lid, state, explicit_mut);
    action
}

fn commit_inline_lesson_undo(
    store: &mut CourseStore,
    sid: &str,
    uid: &str,
    lid: &str,
    state: &mut TeacherViewState,
    check_changed: bool,
) {
    if check_changed {
        let changed = match (&state.inline_lesson_base, find_lesson(store, sid, uid, lid)) {
            (Some((_, _, _, _, base)), Some(cur)) => cur != base,
            _ => false,
        };
        if changed {
            if state.undo_pending.is_none() {
                if let Some((bs, bu, bl, prev_rev, base_lesson)) = state.inline_lesson_base.take() {
                    state.undo_pending = Some(PendingTeacherUndo::Lesson {
                        section_id: bs,
                        unit_id: bu,
                        lesson_id: bl,
                        before: base_lesson,
                        prev_rev,
                    });
                }
            }
            store.mark_content_mutated();
            let new_rev = store.revision();
            state.inline_lesson_base = find_lesson(store, sid, uid, lid)
                .cloned()
                .map(|l| (sid.to_string(), uid.to_string(), lid.to_string(), new_rev, l));
            state.undo_last_touch = Some(Instant::now());
            return;
        }
    }
    state.flush_debounced_undo_if_idle(store);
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
) -> bool {
    let mut changed = false;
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
        let p_card = palette(ui.ctx());
        let card_accent = cur_it
            .map(|it| interaction_category_color(it, p_card.is_dark()))
            .unwrap_or(p_card.domain_teacher);
        accent_card(ui, card_accent, |ui| {
            responsive_action_row(
                ui,
                360.0,
                |ui| {
                    soft_badge(ui, &format!("#{} · {rt_label}", idx + 1), card_accent);
                },
                |ui| {
                    if icon_only_button(ui, Icon::Trash, 14.0, false)
                        .on_hover_text("删除题目")
                        .clicked()
                    {
                        rm_idx = Some(local_i);
                    }
                    if local_i + 1 < len
                        && icon_only_button(ui, Icon::ChevronDown, 14.0, false)
                            .on_hover_text("下移")
                            .clicked()
                    {
                        swap_pair = Some((local_i, local_i + 1));
                    }
                    if local_i > 0
                        && icon_only_button(ui, Icon::ChevronUp, 14.0, false)
                            .on_hover_text("上移")
                            .clicked()
                    {
                        swap_pair = Some((local_i - 1, local_i));
                    }
                    ui.menu_button("AI 改写 ▾", |ui| {
                        if ui.button("直接转为听力辨音题 (零 AI)").clicked() {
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
                            if ui.button("按上方自由指令改写此题").clicked() {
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
                },
            );
            if crate::views::editor::show_interaction_item_editor_simplified(
                ui,
                item,
                vocab_opts,
                expr_opts,
                grammar_opts,
                &format!("tcard_{salt}_{local_i}"),
                course_dir,
                media_err,
                hide_technical_fields,
            ) {
                changed = true;
            }
        });
        if let Some(target_rt) = new_rt {
            *item = switch_runtime_type(item, target_rt);
            changed = true;
        }
        ui.add_space(4.0);
    }
    if let Some((a, b)) = swap_pair {
        items.swap(a, b);
        changed = true;
    } else if let Some(i) = rm_idx {
        items.remove(i);
        changed = true;
    }
    changed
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
    let p_v = palette(ui.ctx());
    let has_input_events = has_edit_input_events(ui.ctx());
    let pending_vocab_idx = match state.undo_pending {
        Some(PendingTeacherUndo::VocabRow { idx, .. }) => Some(idx),
        _ => None,
    };
    ui.horizontal_wrapped(|ui| {
        let sw = clamped_width(ui, 230.0, 120.0);
        ui.add(
            TextEdit::singleline(&mut state.teacher_vocab_search)
                .hint_text("搜索词条 / 释义 / 标签...")
                .desired_width(sw),
        );
        if ui.button("+ 快速新增词条").clicked() {
            state.flush_pending_undo(store);
            store.push_undo();
            store.bundle.vocab.push(VocabEntry {
                id: CourseBundle::next_short_id("w"),
                term: "yeni".to_string(),
                translation: "新的".to_string(),
                pronunciation: None,
                level: Some("A1".to_string()),
                tags: Vec::new(),
                extra: Default::default(),
            });
            store.mark_mutated();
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
                        state.flush_pending_undo(store);
                        store.push_undo();
                        let (merged, touched) =
                            merge_vocab_csv_rows(&store.bundle.vocab, rows, false);
                        store.bundle.vocab = merged;
                        store.mark_mutated();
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
        ui.colored_label(if is_err { p_v.danger } else { p_v.success }, msg);
    }
    ui.add_space(4.0);

    let q = state.teacher_vocab_search.trim().to_lowercase();
    state.ensure_vocab_filter(store, &q);
    let total_rows = state
        .cached_vocab_filter
        .as_ref()
        .map(|(_, _, v)| v.len())
        .unwrap_or(0);

    // Sticky column header above virtualized rows
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new("ID").strong()));
        ui.add_sized([140.0, 18.0], egui::Label::new(RichText::new("词条").strong()));
        ui.add_sized([160.0, 18.0], egui::Label::new(RichText::new("中文释义").strong()));
        ui.add_sized([110.0, 18.0], egui::Label::new(RichText::new("读音").strong()));
        ui.add_sized([140.0, 18.0], egui::Label::new(RichText::new("标签 (tags)").strong()));
        ui.strong("操作");
    });
    ui.separator();

    let mut delete_idx: Option<usize> = None;
    let mut edited_row: Option<(usize, Option<VocabEntry>)> = None;
    let row_h = 26.0_f32;
    ScrollArea::both()
        .id_salt("teacher_vocab_scroll")
        .show_rows(ui, row_h, total_rows, |ui, row_range| {
            let Some((_, _, ref indices)) = state.cached_vocab_filter else {
                return;
            };
            for vis_i in row_range {
                let idx = indices[vis_i];
                let Some(v) = store.bundle.vocab.get_mut(idx) else {
                    continue;
                };
                let need_snapshot = has_input_events && pending_vocab_idx != Some(idx);
                let row_before = if need_snapshot { Some(v.clone()) } else { None };
                let mut row_changed = false;
                ui.push_id(idx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add_sized(
                            [92.0, 20.0],
                            egui::Label::new(RichText::new(&v.id).monospace()).truncate(),
                        );
                        if ui
                            .add(TextEdit::singleline(&mut v.term).desired_width(140.0))
                            .changed()
                        {
                            row_changed = true;
                        }
                        if ui
                            .add(TextEdit::singleline(&mut v.translation).desired_width(160.0))
                            .changed()
                        {
                            row_changed = true;
                        }
                        let mut pron = v.pronunciation.clone().unwrap_or_default();
                        if ui
                            .add(TextEdit::singleline(&mut pron).desired_width(110.0))
                            .changed()
                        {
                            v.pronunciation = if pron.trim().is_empty() {
                                None
                            } else {
                                Some(pron)
                            };
                            row_changed = true;
                        }
                        let mut tags_edit = v.tags.join(", ");
                        if ui
                            .add(TextEdit::singleline(&mut tags_edit).desired_width(140.0))
                            .changed()
                        {
                            v.tags = tags_edit
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                            row_changed = true;
                        }
                        if ui.small_button("删").clicked() {
                            delete_idx = Some(idx);
                        }
                    });
                });
                if row_changed {
                    edited_row = Some((idx, row_before));
                }
            }
        });

    if let Some((idx, before)) = edited_row {
        let same_row = pending_vocab_idx == Some(idx);
        if !same_row {
            if let Some(before_entry) = before {
                state.flush_pending_undo(store);
                let prev_rev = store.revision();
                state.undo_pending = Some(PendingTeacherUndo::VocabRow {
                    idx,
                    before: before_entry,
                    prev_rev,
                });
            }
        }
        store.mark_resources_mutated();
        let new_rrev = store.resources_revision();
        if let Some(slot) = state.vocab_haystacks.get_mut(idx) {
            if let Some(v) = store.bundle.vocab.get(idx) {
                *slot = teacher_vocab_haystack(v);
                state.vocab_haystacks_rev = Some(new_rrev);
            }
        }
        state.undo_last_touch = Some(Instant::now());
    } else {
        state.flush_debounced_undo_if_idle(store);
    }

    if let Some(idx) = delete_idx {
        let id = store.bundle.vocab[idx].id.clone();
        let refs = store.bundle.find_resource_references(ResourceKind::Vocab, &id);
        if !refs.is_empty() {
            state.teacher_vocab_notice = Some((
                format!("词汇 `{id}` 仍被 {} 处引用，请在「资源库」使用替换引用向导删除", refs.len()),
                true,
            ));
        } else {
            state.flush_pending_undo(store);
            store.push_undo();
            store.bundle.vocab.remove(idx);
            store.mark_mutated();
            state.teacher_vocab_notice = Some((format!("已删除词汇 `{id}`"), false));
        }
    }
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
