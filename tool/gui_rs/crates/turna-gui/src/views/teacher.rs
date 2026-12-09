//! Complete Teacher Mode:
//! 1. High-fidelity Learner Tryout Preview (all 17 interaction types + 5 interactive GuideBlocks
//!    + local audio playback + raster/SVG image preview + Turkish special-char bar + wrong-answer AI hint)
//! 2. Inline Teacher Authoring Flow (question cards + item-level AI chip + word-selector quick lesson generator)
//! 3. Teacher Simplified Vocab Table
//!
//! Mirrors `tool/gui/src/teacher/*`.

use std::collections::{BTreeMap, BTreeSet};

use egui::{Color32, RichText, ScrollArea, TextEdit, Ui, Vec2};
use serde_json::{json, Value};
use turna_course_core::{
    iter_lesson_interactions, matches_course_answer, score_read_aloud, CourseBundle, CourseStore,
    InteractionType, Lesson, VocabEntry,
};

use crate::icons::Icon;
use crate::media_player::{show_audio_preview_bar, show_image_preview};
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{elevated_card, pill_badge, secondary_button, segmented_tabs};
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

#[derive(Default)]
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
    pub feedback: Option<(bool, String)>,
    pub correct_count: usize,
    pub answered_count: usize,

    // Inline authoring & word-selector sublesson generator
    pub word_picker_open: bool,
    pub word_picker_search: String,
    pub word_picker_selected: BTreeSet<String>,
    pub teacher_vocab_search: String,
}

impl TeacherViewState {
    fn reset_item(&mut self) {
        self.typed_answer.clear();
        self.selected_option = None;
        self.selected_multi.clear();
        self.selected_bool = None;
        self.reorder_picked.clear();
        self.card_flipped = false;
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

    // Resolve target `(section_id, unit_id, lesson_id)`
    let resolved_ids = resolve_lesson_ids(store, selected);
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
                ui.weak("当前课程还没有可编辑的课时。");
            }
            return action;
        }
        TeacherSubMode::Tryout => {}
    }

    let Some((sid, uid, lid)) = resolved_ids else {
        ui.weak("当前课程还没有可试做的课时。");
        return action;
    };
    let Some(lesson) = find_lesson(store, &sid, &uid, &lid).cloned() else {
        return action;
    };

    if state.current_lesson_id != lesson.id {
        state.reset_lesson(&lesson.id);
    }

    let course_dir = store.course_dir.clone();

    // 1. Guide pages interactive preview (with all 5 GuideBlock types)
    if let Some(pages) = lesson.content.get("pages").and_then(Value::as_array) {
        if !pages.is_empty() {
            show_interactive_guide_preview(ui, pages, state);
            return action;
        }
    }

    // 2. Reading passage header (with image preview)
    if let Some(passage) = lesson.content.get("readingPassage") {
        let title = passage.get("title").and_then(Value::as_str).unwrap_or("阅读材料");
        egui::CollapsingHeader::new(format!("📖 阅读篇章：{title}"))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(img) = passage.get("imageAsset").and_then(Value::as_str) {
                    show_image_preview(ui, course_dir.as_deref(), img, Vec2::new(360.0, 200.0));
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

    // 3. Dialogue scene header
    if let Some(scene) = lesson.content.get("dialogueScene") {
        let title = scene.get("title").and_then(Value::as_str).unwrap_or("情景对话");
        let char_names: BTreeMap<&str, &str> = scene
            .get("characters")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        Some((
                            c.get("id")?.as_str()?,
                            c.get("name")?.as_str()?,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        egui::CollapsingHeader::new(format!("💬 情景对话：{title}"))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(turns) = scene.get("turns").and_then(Value::as_array) {
                    for t in turns {
                        let spk_id = t.get("speakerId").and_then(Value::as_str).unwrap_or("");
                        let spk = char_names.get(spk_id).copied().unwrap_or(spk_id);
                        if let Some(txt) = t.get("text").and_then(Value::as_str) {
                            ui.horizontal(|ui| {
                                ui.colored_label(BRAND_TEAL, RichText::new(format!("{spk}:")).strong());
                                ui.label(txt);
                            });
                        }
                    }
                }
            });
        ui.separator();
    }

    // 4. Listening phases header (audio playback + transcript)
    if let Some(phases) = lesson.content.get("listeningPhases").and_then(Value::as_array) {
        if !phases.is_empty() {
            egui::CollapsingHeader::new(format!("🎧 听力阶段音频 ({} 段)", phases.len()))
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
                                show_audio_preview_bar(ui, course_dir.as_deref(), audio);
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

    let items = iter_lesson_interactions(&lesson);
    if items.is_empty() {
        ui.colored_label(
            WARN_AMBER,
            "该课时为空（无互动题项），可切换至「✏ 内联出题」或编辑视图添加题目。",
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

    let item = items[state.item_index];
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

                // Common media preview on the item
                if let Some(audio) = item.get("audioAsset").and_then(Value::as_str) {
                    show_audio_preview_bar(ui, course_dir.as_deref(), audio);
                }
                if let Some(img) = item.get("imageAsset").and_then(Value::as_str) {
                    show_image_preview(ui, course_dir.as_deref(), img, Vec2::new(320.0, 200.0));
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
                        let pron = vocab_entry
                            .and_then(|v| v.pronunciation.as_deref())
                            .unwrap_or("");
                        if let Some(v) = vocab_entry {
                            if let Some(a) = v.extra.get("audioAsset").and_then(Value::as_str) {
                                show_audio_preview_bar(ui, course_dir.as_deref(), a);
                            }
                        }
                        ui.heading(term);
                        if !pron.is_empty() {
                            ui.weak(format!("/{pron}/"));
                        }
                        ui.add_space(6.0);
                        ui.label(RichText::new(trans).size(16.0));
                        if let Some(ex) = item.get("example").and_then(Value::as_str) {
                            ui.add_space(6.0);
                            ui.weak(format!("例句：{ex}"));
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
                            .or_else(|| gp_entry.map(|g| g.summary.as_str()))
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
                        ui.add_space(8.0);
                        if ui.button("✓ 提交多选判定").clicked() {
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
                                state.feedback = Some((false, format!("正确答案：{}", labels.join(" / "))));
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
                        ui.add_space(8.0);
                        if !state.card_flipped {
                            if ui.button("🔄 翻面查看答案").clicked() {
                                state.card_flipped = true;
                            }
                        } else {
                            ui.separator();
                            ui.label(RichText::new("背面 (Back):").small().weak());
                            ui.label(RichText::new(&back_text).size(16.0));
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
                        // Choice-mode chips for fillBlank when options are provided
                        if rt == "fillBlank" {
                            if let Some(opts) = item.get("options").and_then(Value::as_array) {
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
                            if ui.small_button("重置").clicked() {
                                state.reorder_picked.clear();
                            }
                        });
                        ui.add_space(8.0);
                        if ui.button("✓ 提交判定").clicked() {
                            let expected = correct.join(" ");
                            let ok = matches_course_answer(&built, &expected, &[] as &[&str]);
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
                        ui.add(
                            TextEdit::singleline(&mut state.typed_answer)
                                .hint_text("输入模拟听写文本（如 merhaba nasilsiniz）...")
                                .desired_width(360.0),
                        );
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
                let btype = block.get("type").and_then(Value::as_str).unwrap_or("text");
                egui::Frame::group(ui.style()).show(ui, |ui| match btype {
                    "text" => {
                        if let Some(h) = block.get("heading").and_then(Value::as_str) {
                            if !h.is_empty() {
                                ui.strong(h);
                            }
                        }
                        let t = block
                            .get("text")
                            .or_else(|| block.get("body"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        ui.label(t);
                    }
                    "terms" => {
                        if let Some(t) = block.get("title").and_then(Value::as_str) {
                            ui.strong(format!("📚 {t}"));
                        }
                        if let Some(items) = block.get("items").and_then(Value::as_array) {
                            for it in items {
                                let term = it.get("term").and_then(Value::as_str).unwrap_or("");
                                let meaning = it.get("meaning").and_then(Value::as_str).unwrap_or("");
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
                        let prompt = block.get("prompt").and_then(Value::as_str).unwrap_or("分类练习");
                        ui.strong(format!("🗂 {prompt}"));
                        let cats: Vec<&str> = block
                            .get("categories")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        if let Some(items) = block.get("items").and_then(Value::as_array) {
                            for (i_idx, it) in items.iter().enumerate() {
                                let label = it.get("label").and_then(Value::as_str).unwrap_or("");
                                let expected = it.get("category").and_then(Value::as_str).unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.strong(label);
                                    for c in &cats {
                                        let picked = state
                                            .classification_picks
                                            .get(&(b_idx, i_idx))
                                            .map(String::as_str)
                                            == Some(*c);
                                        if ui.selectable_label(picked, *c).clicked() {
                                            state
                                                .classification_picks
                                                .insert((b_idx, i_idx), (*c).to_string());
                                        }
                                    }
                                    if let Some(cur) = state.classification_picks.get(&(b_idx, i_idx)) {
                                        if cur == expected {
                                            ui.colored_label(SUCCESS_GREEN, "✓");
                                        } else {
                                            ui.colored_label(DANGER_RED, format!("✕ 应属 {expected}"));
                                        }
                                    }
                                });
                            }
                        }
                    }
                    "suffixBuilder" => {
                        let stem = block.get("stem").and_then(Value::as_str).unwrap_or("");
                        let meaning = block.get("meaning").and_then(Value::as_str).unwrap_or("");
                        ui.strong(format!("🧩 词缀构造：{stem} ({meaning})"));
                        let steps = block
                            .get("steps")
                            .and_then(Value::as_array)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let revealed = *state.suffix_step_reveal.get(&b_idx).unwrap_or(&0);
                        for (s_idx, st) in steps.iter().take(revealed + 1).enumerate() {
                            let suf = st.get("suffix").and_then(Value::as_str).unwrap_or("");
                            let res = st.get("result").and_then(Value::as_str).unwrap_or("");
                            let exp = st.get("explanation").and_then(Value::as_str).unwrap_or("");
                            ui.horizontal(|ui| {
                                ui.weak(format!("步骤 {}:", s_idx + 1));
                                ui.colored_label(BRAND_TEAL, RichText::new(format!("{suf} → {res}")).strong());
                                ui.label(exp);
                            });
                        }
                        if revealed + 1 < steps.len() && ui.small_button("➕ 下一步词缀").clicked() {
                            state.suffix_step_reveal.insert(b_idx, revealed + 1);
                        }
                    }
                    "wordOrder" => {
                        let prompt = block.get("prompt").and_then(Value::as_str).unwrap_or("语序演示");
                        let trans = block.get("translation").and_then(Value::as_str).unwrap_or("");
                        ui.strong(format!("🔀 {prompt}"));
                        if let Some(toks) = block.get("tokens").and_then(Value::as_array) {
                            ui.horizontal_wrapped(|ui| {
                                for tok in toks.iter().filter_map(Value::as_str) {
                                    ui.label(
                                        RichText::new(format!(" {tok} "))
                                            .color(Color32::WHITE)
                                            .background_color(BRAND_TEAL),
                                    );
                                }
                            });
                        }
                        if !trans.is_empty() {
                            ui.weak(format!("译文：{trans}"));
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

    ui.horizontal(|ui| {
        if ui.button("🧩 选词一键生成新词练习题").clicked() {
            state.word_picker_open = !state.word_picker_open;
        }
        ui.weak("教师卡片流模式：原地修改题干/答案，点击每题「✨ AI 芯片」可发起单题改写。");
    });

    if state.word_picker_open {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("从词库选词生成 showWord + multipleChoice 题组:");
                ui.add(
                    TextEdit::singleline(&mut state.word_picker_search)
                        .hint_text("过滤词条...")
                        .desired_width(180.0),
                );
                if ui
                    .add_enabled(
                        !state.word_picker_selected.is_empty(),
                        egui::Button::new(format!(
                            "✅ 插入选中 {} 词至本课",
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
                        let stages = lesson
                            .content
                            .entry("stages".to_string())
                            .or_insert_with(|| json!([{ "id": CourseBundle::next_short_id("st"), "name": "新词练习", "items": [] }]));
                        if let Some(first_stage) = stages.as_array_mut().and_then(|a| a.first_mut()) {
                            if let Some(items) = first_stage
                                .as_object_mut()
                                .map(|o| o.entry("items".to_string()).or_insert_with(|| json!([])))
                                .and_then(Value::as_array_mut)
                            {
                                for w in &chosen {
                                    items.push(json!({
                                        "id": CourseBundle::next_short_id("it"),
                                        "runtimeType": "showWord",
                                        "wordId": w.id,
                                        "term": w.term,
                                        "translation": w.translation
                                    }));
                                    let mut opts = vec![w.translation.clone()];
                                    for d in &all_trans {
                                        if opts.len() >= 4 {
                                            break;
                                        }
                                        if d != &w.translation && !opts.contains(d) {
                                            opts.push(d.clone());
                                        }
                                    }
                                    while opts.len() < 4 {
                                        opts.push(format!("干扰项 {}", opts.len()));
                                    }
                                    items.push(json!({
                                        "id": CourseBundle::next_short_id("it"),
                                        "runtimeType": "multipleChoice",
                                        "prompt": format!("「{}」的中文意思是？", w.term),
                                        "options": opts,
                                        "correctIndex": 0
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
    ScrollArea::vertical()
        .id_salt("teacher_inline_cards")
        .show(ui, |ui| {
            let Some(lesson) = find_lesson_mut(store, sid, uid, lid) else {
                return;
            };
            let mut global_idx = 0usize;
            for key in ["stages", "listeningPhases"] {
                if let Some(arr) = lesson.content.get_mut(key).and_then(Value::as_array_mut) {
                    for stage in arr.iter_mut() {
                        if let Some(items) = stage.get_mut("items").and_then(Value::as_array_mut) {
                            for item in items.iter_mut() {
                                let idx = global_idx;
                                global_idx += 1;
                                if let Some(obj) = item.as_object_mut() {
                                    let rt = obj
                                        .get("runtimeType")
                                        .and_then(Value::as_str)
                                        .unwrap_or("unknown")
                                        .to_string();
                                    egui::Frame::group(ui.style()).show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.colored_label(BRAND_TEAL, RichText::new(format!("#{} [{rt}]", idx + 1)).strong());
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                ui.menu_button("✨ AI 改写芯片", |ui| {
                                                    for (label, instr) in [
                                                        ("改写更自然", "保持考点不变，把题干和表达改写得更自然地道"),
                                                        ("生成一道相似题", "基于该题考点改写为一道难度相当的新题"),
                                                        ("强化干扰项", "优化错误选项使其更具教学区分度与合理性"),
                                                        ("转为听力辨音题", "保留核心句意，转为 listenAndPick 听力选择题"),
                                                    ] {
                                                        if ui.button(label).clicked() {
                                                            action = TeacherAction::RequestItemAiRewrite {
                                                                section_id: sid.to_string(),
                                                                unit_id: uid.to_string(),
                                                                lesson_id: lid.to_string(),
                                                                item_index: idx,
                                                                instruction: instr.to_string(),
                                                            };
                                                            ui.close_menu();
                                                        }
                                                    }
                                                });
                                            });
                                        });
                                        let pk = if obj.contains_key("prompt") {
                                            "prompt"
                                        } else if obj.contains_key("sentence") {
                                            "sentence"
                                        } else if obj.contains_key("statement") {
                                            "statement"
                                        } else if obj.contains_key("term") {
                                            "term"
                                        } else {
                                            "prompt"
                                        };
                                        let mut pval = obj.get(pk).and_then(Value::as_str).unwrap_or("").to_string();
                                        ui.horizontal(|ui| {
                                            ui.label(format!("{pk}:"));
                                            if ui.add(TextEdit::singleline(&mut pval).desired_width(420.0)).changed() {
                                                obj.insert(pk.to_string(), Value::String(pval));
                                            }
                                        });
                                        if let Some(ans) = obj.get("answer").and_then(Value::as_str) {
                                            let mut aval = ans.to_string();
                                            ui.horizontal(|ui| {
                                                ui.label("answer:");
                                                if ui.add(TextEdit::singleline(&mut aval).desired_width(260.0)).changed() {
                                                    obj.insert("answer".to_string(), Value::String(aval));
                                                }
                                            });
                                        }
                                    });
                                    ui.add_space(4.0);
                                }
                            }
                        }
                    }
                }
            }
            if global_idx == 0 {
                ui.weak("本课暂无题项，可点击上方「选词一键生成新词练习题」或切至编辑视图添加。");
            }
        });

    store.push_undo_if_changed(before);
    action
}

/// Simplified Teacher Vocab Table (mirrors `teacher/vocab_table.py`).
fn show_teacher_vocab_table(ui: &mut Ui, store: &mut CourseStore, state: &mut TeacherViewState) {
    let before = store.bundle.clone();
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(
            TextEdit::singleline(&mut state.teacher_vocab_search)
                .hint_text("搜索词条 / 释义 / 标签...")
                .desired_width(260.0),
        );
        if ui.button("➕ 快速新增词条").clicked() {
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
        ui.weak(format!("共 {} 条词汇", store.bundle.vocab.len()));
    });
    ui.separator();

    let q = state.teacher_vocab_search.trim().to_lowercase();
    ScrollArea::vertical()
        .id_salt("teacher_vocab_scroll")
        .show(ui, |ui| {
            egui::Grid::new("teacher_vocab_grid")
                .striped(true)
                .num_columns(5)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("ID");
                    ui.strong("词条");
                    ui.strong("中文释义");
                    ui.strong("读音");
                    ui.strong("标签 (tags)");
                    ui.end_row();

                    for v in &mut store.bundle.vocab {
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
                        if ui.add(TextEdit::singleline(&mut pron).desired_width(120.0)).changed() {
                            v.pronunciation = if pron.trim().is_empty() {
                                None
                            } else {
                                Some(pron)
                            };
                        }
                        let mut tags_edit = tags_str;
                        if ui.add(TextEdit::singleline(&mut tags_edit).desired_width(150.0)).changed() {
                            v.tags = tags_edit
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                        }
                        ui.end_row();
                    }
                });
        });

    store.push_undo_if_changed(before);
}

fn resolve_lesson_ids(
    store: &CourseStore,
    selected: &SelectedNode,
) -> Option<(String, String, String)> {
    if let SelectedNode::Lesson {
        section_id,
        unit_id,
        lesson_id,
    } = selected
    {
        if find_lesson(store, section_id, unit_id, lesson_id).is_some() {
            return Some((section_id.clone(), unit_id.clone(), lesson_id.clone()));
        }
    }
    for s in &store.bundle.sections {
        for u in &s.units {
            if let Some(l) = u.lessons.first() {
                return Some((s.id.clone(), u.id.clone(), l.id.clone()));
            }
        }
    }
    None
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
