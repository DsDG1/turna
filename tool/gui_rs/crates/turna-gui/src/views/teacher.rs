//! Teacher Preview & Interactive Tryout Mode.
//!
//! Mirrors `tool/gui/src/teacher/` + `backend/answer_grading.py`:
//! lets authors step through a lesson's interactions as a learner and grades
//! answers with the exact same Turkish-aware logic as the mobile app.

use egui::{RichText, ScrollArea, TextEdit, Ui};
use serde_json::Value;
use turna_course_core::{
    iter_lesson_interactions, matches_course_answer, score_read_aloud, CourseStore, Lesson,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

#[derive(Default)]
pub struct TeacherViewState {
    pub current_lesson_id: String,
    pub item_index: usize,
    pub typed_answer: String,
    pub selected_option: Option<usize>,
    pub selected_bool: Option<bool>,
    pub reorder_picked: Vec<usize>,
    pub feedback: Option<(bool, String)>,
    pub correct_count: usize,
    pub answered_count: usize,
}

impl TeacherViewState {
    fn reset_item(&mut self) {
        self.typed_answer.clear();
        self.selected_option = None;
        self.selected_bool = None;
        self.reorder_picked.clear();
        self.feedback = None;
    }

    fn reset_lesson(&mut self, lesson_id: &str) {
        self.current_lesson_id = lesson_id.to_string();
        self.item_index = 0;
        self.correct_count = 0;
        self.answered_count = 0;
        self.reset_item();
    }
}

pub fn show_teacher_view(
    ui: &mut Ui,
    store: &CourseStore,
    selected: &mut SelectedNode,
    state: &mut TeacherViewState,
) {
    // Resolve target lesson from `selected` or first available lesson
    let lesson_opt: Option<&Lesson> = match selected {
        SelectedNode::Lesson {
            section_id,
            unit_id,
            lesson_id,
        } => store
            .bundle
            .sections
            .iter()
            .find(|s| s.id == *section_id)
            .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
            .and_then(|u| u.lessons.iter().find(|l| l.id == *lesson_id)),
        _ => None,
    }
    .or_else(|| {
        for s in &store.bundle.sections {
            for u in &s.units {
                if let Some(l) = u.lessons.first() {
                    return Some(l);
                }
            }
        }
        None
    });

    let cur_lesson_id = lesson_opt.map(|l| l.id.clone()).unwrap_or_default();
    let mut next_selected: Option<SelectedNode> = None;

    ui.horizontal(|ui| {
        ui.heading("🎓 教师试做模式");
        ui.separator();
        // Quick lesson selector dropdown
        let cur_label = lesson_opt
            .map(|l| format!("{} ({})", l.name, l.template_type().label()))
            .unwrap_or_else(|| "请选择课时".to_string());
        egui::ComboBox::from_id_salt("teacher_lesson_picker")
            .selected_text(cur_label)
            .width(300.0)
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

        if let Some(l) = lesson_opt {
            if ui.button("🔄 重新试做本课").clicked() {
                state.reset_lesson(&l.id);
            }
        }
    });
    if let Some(ns) = next_selected {
        *selected = ns;
    }
    ui.separator();

    let Some(lesson) = lesson_opt else {
        ui.weak("当前课程还没有可试做的课时。");
        return;
    };

    if state.current_lesson_id != lesson.id {
        state.reset_lesson(&lesson.id);
    }

    // Guide pages preview
    if let Some(pages) = lesson.content.get("pages").and_then(Value::as_array) {
        if !pages.is_empty() {
            ui.label(RichText::new(format!("📄 导览课 ({} 页)", pages.len())).strong().color(BRAND_TEAL));
            ScrollArea::vertical().show(ui, |ui| {
                for (i, p) in pages.iter().enumerate() {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        let title = p.get("title").and_then(Value::as_str).unwrap_or("(无标题)");
                        let kicker = p.get("kicker").and_then(Value::as_str).unwrap_or("");
                        let body = p
                            .get("intro")
                            .or_else(|| p.get("body"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        ui.strong(format!("第 {} 页 · {title}", i + 1));
                        if !kicker.is_empty() {
                            ui.weak(kicker);
                        }
                        ui.label(body);
                    });
                    ui.add_space(6.0);
                }
            });
            return;
        }
    }

    // Optional reading passage header
    if let Some(passage) = lesson.content.get("readingPassage") {
        let title = passage.get("title").and_then(Value::as_str).unwrap_or("阅读材料");
        egui::CollapsingHeader::new(format!("📖 展开阅读篇章：{title}"))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(paras) = passage.get("paragraphs").and_then(Value::as_array) {
                    for p in paras.iter().filter_map(Value::as_str) {
                        ui.label(p);
                        ui.add_space(4.0);
                    }
                }
            });
        ui.separator();
    }

    let items = iter_lesson_interactions(lesson);
    if items.is_empty() {
        ui.colored_label(WARN_AMBER, "该课时为空（无互动题项），请在编辑视图添加题目或套用预设。");
        return;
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
    ui.add_space(10.0);

    let item = items[state.item_index];
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_width(520.0);
        ui.horizontal(|ui| {
            ui.colored_label(BRAND_TEAL, RichText::new(format!("[{rt}]")).strong());
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                ui.monospace(id);
            }
        });
        ui.separator();

        match rt {
            "showWord" | "showExpression" | "grammarTip" => {
                let term = item
                    .get("term")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let trans = item
                    .get("translation")
                    .or_else(|| item.get("explanation"))
                    .or_else(|| item.get("body"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                ui.heading(term);
                ui.add_space(6.0);
                ui.label(RichText::new(trans).size(16.0));
                if let Some(ex) = item.get("example").and_then(Value::as_str) {
                    ui.add_space(6.0);
                    ui.weak(format!("例句：{ex}"));
                }
            }
            "multipleChoice" | "listenAndPick" | "readingMcq" => {
                let prompt = item
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("请选择正确答案");
                ui.heading(prompt);
                if let Some(audio) = item.get("audioAsset").and_then(Value::as_str) {
                    if !audio.is_empty() {
                        ui.weak(format!("🔊 音频：{audio}"));
                    }
                }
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
            "readingTrueFalse" => {
                let stmt = item
                    .get("statement")
                    .and_then(Value::as_str)
                    .unwrap_or("");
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
                            format!("正确答案：{}", if ans { "正确 (True)" } else { "错误 (False)" }),
                        ));
                    }
                }
            }
            "fillBlank" | "typeTheWord" | "translateSentence" | "readingShortAnswer" => {
                let prompt = item
                    .get("sentence")
                    .or_else(|| item.get("source"))
                    .or_else(|| item.get("prompt"))
                    .and_then(Value::as_str)
                    .unwrap_or("请输入答案");
                ui.heading(prompt);
                if let Some(hint) = item.get("hint").and_then(Value::as_str) {
                    if !hint.is_empty() {
                        ui.weak(format!("提示：{hint}"));
                    }
                }
                ui.add_space(8.0);
                ui.add(
                    TextEdit::singleline(&mut state.typed_answer)
                        .hint_text("输入答案（支持土耳其语 İ/ı 大小写与标点容错）...")
                        .desired_width(360.0),
                );
                ui.add_space(8.0);
                if ui.button("✓ 提交判定").clicked() {
                    let canonical = item
                        .get("answer")
                        .or_else(|| item.get("expected"))
                        .or_else(|| item.get("expectedAnswer"))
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
                        if ui
                            .add_enabled(!used, egui::Button::new(*tok))
                            .clicked()
                        {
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
                let target = item
                    .get("targetText")
                    .and_then(Value::as_str)
                    .unwrap_or("");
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
                        .map(|w| if w.matched { format!("✓{}", w.word) } else { format!("✕{}", w.word) })
                        .collect::<Vec<_>>()
                        .join(" ");
                    state.feedback = Some((
                        score.passed,
                        format!("命中率 {pct}%（阈值 60%）· {words_summary}"),
                    ));
                }
            }
            _ => {
                ui.label("该题型暂以 JSON 预览呈现：");
                let pretty = serde_json::to_string_pretty(item).unwrap_or_default();
                ui.monospace(pretty);
            }
        }

        if let Some((ok, msg)) = &state.feedback {
            ui.add_space(8.0);
            let color = if *ok { SUCCESS_GREEN } else { DANGER_RED };
            ui.colored_label(color, RichText::new(msg).strong());
        }
    });

    ui.add_space(12.0);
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
}
