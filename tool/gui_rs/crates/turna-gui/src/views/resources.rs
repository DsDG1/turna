//! Resource Editor view: vocab, expressions, grammar_points tables + full columns
//! (pos, tags, audioAsset picker+preview, introducedInLessonId, learningGoal, practiceItems dialog),
//! multi-select batch delete, CSV/resource-pack merge-vs-replace, full dedupe/conflict dialog, and Git Library tab.

use std::collections::BTreeSet;

use egui::{ComboBox, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use turna_course_core::{
    detect_duplicates, detect_term_conflicts, export_expressions_csv, export_grammar_csv,
    export_resource_pack, export_vocab_csv, import_expressions_csv, import_grammar_csv,
    import_resource_pack, import_vocab_csv, CourseBundle, CourseStore, DuplicateTerm,
    ExpressionEntry, GrammarPoint, InteractionType, MediaKind, ResourceKind, TermConflict,
    VocabEntry,
};

use crate::dialogs::pick_course_media_file;
use crate::icons::Icon;
use crate::media_player::show_audio_preview_bar;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{primary_button, segmented_tabs};
use crate::views::git_library::{show_git_library_view, GitLibraryState};

const POS_CHOICES: &[(&str, &str)] = &[
    ("", "（无）"),
    ("noun", "名词 (noun)"),
    ("verb", "动词 (verb)"),
    ("adjective", "形容词 (adjective)"),
    ("adverb", "副词 (adverb)"),
    ("pronoun", "代词 (pronoun)"),
    ("preposition", "介词/后置词 (preposition)"),
    ("conjunction", "连词 (conjunction)"),
    ("interjection", "感叹词 (interjection)"),
    ("numeral", "数词 (numeral)"),
    ("particle", "助词 (particle)"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceTab {
    Vocab,
    Expressions,
    Grammar,
    GitLibrary,
}

pub struct ResourcesState {
    pub tab: ResourceTab,
    pub search: String,
    pub notice: Option<(String, bool)>,
    pub selected_ids: BTreeSet<String>,
    pub pack_replace_mode: bool,
    pub audit_modal_open: bool,
    pub last_duplicates: Vec<DuplicateTerm>,
    pub last_conflicts: Vec<TermConflict>,
    pub practice_editor_grammar_id: Option<String>,
    pub git_state: GitLibraryState,
}

impl Default for ResourcesState {
    fn default() -> Self {
        Self {
            tab: ResourceTab::Vocab,
            search: String::new(),
            notice: None,
            selected_ids: BTreeSet::new(),
            pack_replace_mode: false,
            audit_modal_open: false,
            last_duplicates: Vec::new(),
            last_conflicts: Vec::new(),
            practice_editor_grammar_id: None,
            git_state: GitLibraryState::default(),
        }
    }
}

pub fn show_resources_view(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut ResourcesState,
    rt: &Runtime,
) {
    let prev_tab = state.tab;
    let p = palette(ui.ctx());
    let v_lbl = format!("词汇 ({})", store.bundle.vocab.len());
    let e_lbl = format!("常用表达 ({})", store.bundle.expressions.len());
    let g_lbl = format!("语法点 ({})", store.bundle.grammar_points.len());
    ui.horizontal(|ui| {
        ui.add(Icon::Library.widget(20.0, p.accent_text));
        ui.heading("语言资源库");
        ui.add_space(8.0);
        segmented_tabs(
            ui,
            &mut state.tab,
            &[
                (ResourceTab::Vocab, Some(Icon::BookOpen), v_lbl.as_str()),
                (ResourceTab::Expressions, Some(Icon::Tag), e_lbl.as_str()),
                (ResourceTab::Grammar, Some(Icon::FileText), g_lbl.as_str()),
                (ResourceTab::GitLibrary, Some(Icon::GitBranch), "Git 资源库"),
            ],
        );
    });
    if state.tab != prev_tab {
        state.selected_ids.clear();
    }
    ui.separator();

    if state.tab == ResourceTab::GitLibrary {
        show_git_library_view(ui, store, &mut state.git_state, rt);
        return;
    }

    let before = store.bundle.clone();
    let mut undo_pushed = false;

    ui.horizontal_wrapped(|ui| {
        ui.label("🔍 搜索:");
        ui.add(
            TextEdit::singleline(&mut state.search)
                .hint_text("按 ID / 词条 / 翻译 / 标签过滤...")
                .desired_width(220.0),
        );
        if primary_button(ui, Some(Icon::Plus), "新增条目").clicked() {
            undo_pushed = true;
            store.push_undo();
            match state.tab {
                ResourceTab::Vocab => {
                    store.bundle.vocab.push(VocabEntry {
                        id: CourseBundle::next_short_id("w"),
                        term: "new_word".to_string(),
                        translation: String::new(),
                        ..Default::default()
                    });
                }
                ResourceTab::Expressions => {
                    store.bundle.expressions.push(ExpressionEntry {
                        id: CourseBundle::next_short_id("e"),
                        term: "new_expression".to_string(),
                        translation: String::new(),
                        ..Default::default()
                    });
                }
                ResourceTab::Grammar => {
                    store.bundle.grammar_points.push(GrammarPoint {
                        id: CourseBundle::next_short_id("g"),
                        title: "新语法点".to_string(),
                        ..Default::default()
                    });
                }
                ResourceTab::GitLibrary => {}
            }
            state.notice = None;
        }

        if !state.selected_ids.is_empty()
            && ui
                .button(format!("🗑 批量删除选中 ({})", state.selected_ids.len()))
                .clicked()
        {
            let ids: Vec<String> = state.selected_ids.iter().cloned().collect();
            let mut blocked = Vec::new();
            let mut deletable = Vec::new();
            let kind = match state.tab {
                ResourceTab::Vocab => ResourceKind::Vocab,
                ResourceTab::Expressions => ResourceKind::Expression,
                ResourceTab::Grammar => ResourceKind::GrammarPoint,
                ResourceTab::GitLibrary => ResourceKind::Vocab,
            };
            for id in ids {
                let refs = store.bundle.find_resource_references(kind, &id);
                if refs.is_empty() {
                    deletable.push(id);
                } else {
                    blocked.push(id);
                }
            }
            if !deletable.is_empty() {
                undo_pushed = true;
                store.push_undo();
                match state.tab {
                    ResourceTab::Vocab => store.bundle.vocab.retain(|v| !deletable.contains(&v.id)),
                    ResourceTab::Expressions => store
                        .bundle
                        .expressions
                        .retain(|e| !deletable.contains(&e.id)),
                    ResourceTab::Grammar => store
                        .bundle
                        .grammar_points
                        .retain(|g| !deletable.contains(&g.id)),
                    ResourceTab::GitLibrary => {}
                }
            }
            state.selected_ids.clear();
            if blocked.is_empty() {
                state.notice = Some((format!("已批量删除 {} 条资源", deletable.len()), false));
            } else {
                state.notice = Some((
                    format!(
                        "已删除 {} 条；{} 条因仍被课时引用而被保护跳过（{}）",
                        deletable.len(),
                        blocked.len(),
                        blocked.join(", ")
                    ),
                    true,
                ));
            }
        }

        ui.separator();
        match state.tab {
            ResourceTab::Vocab => {
                if ui.button("📤 导出 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("vocab.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                    {
                        match export_vocab_csv(&store.bundle.vocab, &path) {
                            Ok(()) => {
                                state.notice =
                                    Some((format!("已导出 CSV: {}", path.display()), false));
                            }
                            Err(e) => state.notice = Some((format!("导出失败: {e}"), true)),
                        }
                    }
                }
                if ui.button("📥 导入 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                    {
                        match import_vocab_csv(&path) {
                            Ok(rows) => {
                                undo_pushed = true;
                                store.push_undo();
                                let mut added = 0usize;
                                let mut updated = 0usize;
                                for row in rows {
                                    if let Some(ex) =
                                        store.bundle.vocab.iter_mut().find(|v| v.id == row.id)
                                    {
                                        *ex = row;
                                        updated += 1;
                                    } else {
                                        store.bundle.vocab.push(row);
                                        added += 1;
                                    }
                                }
                                state.notice = Some((
                                    format!("导入词汇 CSV 成功：新增 {added}，更新 {updated}"),
                                    false,
                                ));
                            }
                            Err(e) => state.notice = Some((format!("导入失败: {e}"), true)),
                        }
                    }
                }
            }
            ResourceTab::Expressions => {
                if ui.button("📤 导出 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("expressions.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                    {
                        match export_expressions_csv(&store.bundle.expressions, &path) {
                            Ok(()) => {
                                state.notice =
                                    Some((format!("已导出 CSV: {}", path.display()), false));
                            }
                            Err(e) => state.notice = Some((format!("导出失败: {e}"), true)),
                        }
                    }
                }
                if ui.button("📥 导入 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                    {
                        match import_expressions_csv(&store.bundle.expressions, &path) {
                            Ok((merged, count)) => {
                                undo_pushed = true;
                                store.push_undo();
                                store.bundle.expressions = merged;
                                state.notice = Some((
                                    format!("导入表达 CSV 成功：合并 {count} 条"),
                                    false,
                                ));
                            }
                            Err(e) => state.notice = Some((format!("导入失败: {e}"), true)),
                        }
                    }
                }
            }
            ResourceTab::Grammar => {
                if ui.button("📤 导出 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("grammar_points.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                    {
                        match export_grammar_csv(&store.bundle.grammar_points, &path) {
                            Ok(()) => {
                                state.notice =
                                    Some((format!("已导出 CSV: {}", path.display()), false));
                            }
                            Err(e) => state.notice = Some((format!("导出失败: {e}"), true)),
                        }
                    }
                }
                if ui.button("📥 导入 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                    {
                        match import_grammar_csv(&store.bundle.grammar_points, &path) {
                            Ok((merged, count)) => {
                                undo_pushed = true;
                                store.push_undo();
                                store.bundle.grammar_points = merged;
                                state.notice = Some((
                                    format!("导入语法 CSV 成功：合并 {count} 条"),
                                    false,
                                ));
                            }
                            Err(e) => state.notice = Some((format!("导入失败: {e}"), true)),
                        }
                    }
                }
            }
            ResourceTab::GitLibrary => {}
        }

        ui.separator();
        if ui.button("🔍 查重与释义冲突").clicked() {
            state.last_duplicates = detect_duplicates(&store.bundle);
            state.last_conflicts = detect_term_conflicts(&store.bundle);
            state.audit_modal_open = true;
            state.notice = Some((
                format!(
                    "查重 {} 组，释义冲突 {} 组",
                    state.last_duplicates.len(),
                    state.last_conflicts.len()
                ),
                !state.last_duplicates.is_empty() || !state.last_conflicts.is_empty(),
            ));
        }

        if ui.button("📦 导出资源包").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_file_name("turna_resources.json")
                .add_filter("JSON", &["json"])
                .save_file()
            {
                match export_resource_pack(&store.bundle, &path) {
                    Ok(()) => {
                        state.notice =
                            Some((format!("已导出资源包: {}", path.display()), false));
                    }
                    Err(e) => state.notice = Some((format!("导出资源包失败: {e}"), true)),
                }
            }
        }
        ui.checkbox(&mut state.pack_replace_mode, "替换模式");
        if ui.button("📥 导入资源包").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
            {
                undo_pushed = true;
                store.push_undo();
                match import_resource_pack(&mut store.bundle, &path, state.pack_replace_mode) {
                    Ok(c) => {
                        let mode_lbl = if state.pack_replace_mode { "完全替换" } else { "合并" };
                        state.notice = Some((
                            format!(
                                "导入资源包（{mode_lbl}）：词汇 {}，表达 {}，语法 {}",
                                c.vocab, c.expressions, c.grammar_points
                            ),
                            false,
                        ));
                    }
                    Err(e) => {
                        store.undo();
                        state.notice = Some((format!("导入资源包失败: {e}"), true));
                    }
                }
            }
        }
    });

    if let Some((msg, is_err)) = &state.notice {
        ui.colored_label(
            if *is_err { WARN_AMBER } else { SUCCESS_GREEN },
            msg,
        );
    }
    ui.separator();

    let query = state.search.trim().to_lowercase();
    let course_dir = store.course_dir.clone();

    match state.tab {
        ResourceTab::Vocab => {
            show_vocab_table(ui, store, &query, state, course_dir.as_deref(), &mut undo_pushed);
        }
        ResourceTab::Expressions => {
            show_expressions_table(ui, store, &query, state, &mut undo_pushed);
        }
        ResourceTab::Grammar => {
            show_grammar_table(ui, store, &query, state, &mut undo_pushed);
        }
        ResourceTab::GitLibrary => {}
    }

    // Grammar PracticeItems modal dialog
    if let Some(gp_id) = state.practice_editor_grammar_id.clone() {
        let mut open = true;
        egui::Window::new(format!("✏ 语法配套练习编辑 ({gp_id})"))
            .open(&mut open)
            .default_size([640.0, 440.0])
            .resizable(true)
            .show(ui.ctx(), |ui| {
                if let Some(gp) = store
                    .bundle
                    .grammar_points
                    .iter_mut()
                    .find(|g| g.id == gp_id)
                {
                    ui.horizontal(|ui| {
                        ui.strong(format!("语法点：{}", gp.title));
                        for it in [
                            InteractionType::MultipleChoice,
                            InteractionType::FillBlank,
                            InteractionType::TranslateSentence,
                        ] {
                            if ui.small_button(format!("+ {}", it.label())).clicked() {
                                let arr = gp
                                    .extra
                                    .entry("practiceItems".to_string())
                                    .or_insert_with(|| json!([]));
                                if let Some(list) = arr.as_array_mut() {
                                    list.push(it.default_item_json());
                                }
                            }
                        }
                    });
                    ui.separator();
                    ScrollArea::vertical()
                        .id_salt("gp_practice_scroll")
                        .show(ui, |ui| {
                            if let Some(list) = gp
                                .extra
                                .get_mut("practiceItems")
                                .and_then(Value::as_array_mut)
                            {
                                let mut rm = None;
                                for (idx, item) in list.iter_mut().enumerate() {
                                    if let Some(obj) = item.as_object_mut() {
                                        let rt = obj
                                            .get("runtimeType")
                                            .and_then(Value::as_str)
                                            .unwrap_or("item")
                                            .to_string();
                                        egui::Frame::group(ui.style()).show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.colored_label(
                                                    BRAND_TEAL,
                                                    format!("#{} [{rt}]", idx + 1),
                                                );
                                                if ui.small_button("🗑").clicked() {
                                                    rm = Some(idx);
                                                }
                                            });
                                            let pk = if obj.contains_key("prompt") {
                                                "prompt"
                                            } else if obj.contains_key("sentence") {
                                                "sentence"
                                            } else {
                                                "prompt"
                                            };
                                            let mut pval = obj
                                                .get(pk)
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                                .to_string();
                                            ui.horizontal(|ui| {
                                                ui.label(format!("{pk}:"));
                                                if ui
                                                    .add(
                                                        TextEdit::singleline(&mut pval)
                                                            .desired_width(380.0),
                                                    )
                                                    .changed()
                                                {
                                                    obj.insert(pk.to_string(), Value::String(pval));
                                                }
                                            });
                                            if let Some(ans) =
                                                obj.get("answer").and_then(Value::as_str)
                                            {
                                                let mut aval = ans.to_string();
                                                ui.horizontal(|ui| {
                                                    ui.label("answer:");
                                                    if ui
                                                        .add(
                                                            TextEdit::singleline(&mut aval)
                                                                .desired_width(240.0),
                                                        )
                                                        .changed()
                                                    {
                                                        obj.insert(
                                                            "answer".to_string(),
                                                            Value::String(aval),
                                                        );
                                                    }
                                                });
                                            }
                                        });
                                        ui.add_space(4.0);
                                    }
                                }
                                if let Some(i) = rm {
                                    list.remove(i);
                                }
                            } else {
                                ui.weak("暂无配套练习题，点击上方按钮添加。");
                            }
                        });
                }
            });
        if !open {
            state.practice_editor_grammar_id = None;
        }
    }

    // Full Duplicates & Conflicts Modal
    if state.audit_modal_open {
        let mut open = true;
        egui::Window::new("🔍 资源查重与释义冲突报告")
            .open(&mut open)
            .default_size([640.0, 440.0])
            .resizable(true)
            .show(ui.ctx(), |ui| {
                ui.label(
                    RichText::new(format!(
                        "重复词条 {} 组 · 释义冲突 {} 组",
                        state.last_duplicates.len(),
                        state.last_conflicts.len()
                    ))
                    .strong()
                    .color(BRAND_TEAL),
                );
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("resource_audit_modal_scroll")
                    .show(ui, |ui| {
                        if state.last_duplicates.is_empty() && state.last_conflicts.is_empty() {
                            ui.colored_label(SUCCESS_GREEN, "✅ 未检测到重复词条或释义冲突！");
                        }
                        if !state.last_duplicates.is_empty() {
                            ui.strong("重复词条:");
                            for d in &state.last_duplicates {
                                ui.horizontal(|ui| {
                                    ui.colored_label(WARN_AMBER, format!("[{}]", d.table));
                                    ui.strong(&d.term);
                                    ui.monospace(&d.id);
                                    ui.weak(format!("与 {} 重复", d.duplicate_in));
                                });
                            }
                            ui.add_space(8.0);
                        }
                        if !state.last_conflicts.is_empty() {
                            ui.strong("同词异译冲突:");
                            for c in &state.last_conflicts {
                                ui.horizontal(|ui| {
                                    ui.colored_label(DANGER_RED, &c.term);
                                    ui.label(format!(
                                        "词汇({})={} vs 表达({})={}",
                                        c.vocab_id, c.vocab_translation, c.expr_id, c.expr_translation
                                    ));
                                });
                            }
                        }
                    });
            });
        if !open {
            state.audit_modal_open = false;
        }
    }

    if !undo_pushed {
        store.push_undo_if_changed(before);
    }
}

fn show_vocab_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    query: &str,
    state: &mut ResourcesState,
    course_dir: Option<&std::path::Path>,
    undo_pushed: &mut bool,
) {
    let mut delete_idx: Option<usize> = None;
    ScrollArea::both()
        .id_salt("vocab_table_scroll")
        .show(ui, |ui| {
            egui::Grid::new("vocab_grid")
                .striped(true)
                .num_columns(10)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("选");
                    ui.strong("ID");
                    ui.strong("词条");
                    ui.strong("释义");
                    ui.strong("词性 (pos)");
                    ui.strong("等级");
                    ui.strong("标签 (tags)");
                    ui.strong("音频 (audioAsset)");
                    ui.strong("引入课 / 学习目标");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, v) in store.bundle.vocab.iter_mut().enumerate() {
                        let tags_str = v.tags.join(", ");
                        if !query.is_empty()
                            && !v.id.to_lowercase().contains(query)
                            && !v.term.to_lowercase().contains(query)
                            && !v.translation.to_lowercase().contains(query)
                            && !tags_str.to_lowercase().contains(query)
                        {
                            continue;
                        }
                        let mut sel = state.selected_ids.contains(&v.id);
                        if ui.checkbox(&mut sel, "").changed() {
                            if sel {
                                state.selected_ids.insert(v.id.clone());
                            } else {
                                state.selected_ids.remove(&v.id);
                            }
                        }
                        ui.monospace(&v.id);
                        ui.add(TextEdit::singleline(&mut v.term).desired_width(120.0));
                        ui.add(TextEdit::singleline(&mut v.translation).desired_width(130.0));

                        // POS dropdown
                        let mut cur_pos = v
                            .extra
                            .get("pos")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let pos_label = POS_CHOICES
                            .iter()
                            .find(|(k, _)| *k == cur_pos.as_str())
                            .map(|(_, l)| *l)
                            .unwrap_or(cur_pos.as_str());
                        let prev_pos = cur_pos.clone();
                        ComboBox::from_id_salt(format!("v_pos_{idx}"))
                            .selected_text(pos_label)
                            .width(105.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in POS_CHOICES {
                                    ui.selectable_value(&mut cur_pos, (*k).to_string(), *l);
                                }
                            });
                        if cur_pos != prev_pos {
                            if cur_pos.is_empty() {
                                v.extra.remove("pos");
                            } else {
                                v.extra.insert("pos".to_string(), Value::String(cur_pos));
                            }
                        }

                        // Level
                        let mut lvl = v.level.clone().unwrap_or_default();
                        if ui.add(TextEdit::singleline(&mut lvl).desired_width(48.0)).changed() {
                            v.level = if lvl.trim().is_empty() { None } else { Some(lvl) };
                        }

                        // Tags
                        let mut tags_edit = tags_str;
                        if ui.add(TextEdit::singleline(&mut tags_edit).desired_width(110.0)).changed() {
                            v.tags = tags_edit
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                        }

                        // Audio asset + picker + preview
                        ui.horizontal(|ui| {
                            let mut audio = v
                                .extra
                                .get("audioAsset")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if ui.add(TextEdit::singleline(&mut audio).desired_width(100.0)).changed() {
                                if audio.trim().is_empty() {
                                    v.extra.remove("audioAsset");
                                } else {
                                    v.extra
                                        .insert("audioAsset".to_string(), Value::String(audio.clone()));
                                }
                            }
                            if ui.small_button("📁").on_hover_text("选择音频").clicked() {
                                if let Ok(Some(rel)) =
                                    pick_course_media_file(course_dir, MediaKind::Audio, Some("audio"))
                                {
                                    v.extra.insert("audioAsset".to_string(), Value::String(rel));
                                }
                            }
                            if let Some(a) = v.extra.get("audioAsset").and_then(Value::as_str) {
                                if !a.is_empty() {
                                    show_audio_preview_bar(ui, course_dir, a);
                                }
                            }
                        });

                        // introducedInLessonId + learningGoal
                        ui.horizontal(|ui| {
                            let mut intro = v
                                .extra
                                .get("introducedInLessonId")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if ui
                                .add(
                                    TextEdit::singleline(&mut intro)
                                        .hint_text("引入课 ID")
                                        .desired_width(90.0),
                                )
                                .changed()
                            {
                                if intro.trim().is_empty() {
                                    v.extra.remove("introducedInLessonId");
                                } else {
                                    v.extra.insert(
                                        "introducedInLessonId".to_string(),
                                        Value::String(intro),
                                    );
                                }
                            }
                            let mut goal = v
                                .extra
                                .get("learningGoal")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if ui
                                .add(
                                    TextEdit::singleline(&mut goal)
                                        .hint_text("目标")
                                        .desired_width(90.0),
                                )
                                .changed()
                            {
                                if goal.trim().is_empty() {
                                    v.extra.remove("learningGoal");
                                } else {
                                    v.extra
                                        .insert("learningGoal".to_string(), Value::String(goal));
                                }
                            }
                        });

                        if ui.small_button("🗑").clicked() {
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
            state.notice = Some((
                format!(
                    "无法删除词汇 `{id}`：仍被 {} 处引用（例如 {}）",
                    refs.len(),
                    refs.first().cloned().unwrap_or_default()
                ),
                true,
            ));
        } else {
            *undo_pushed = true;
            store.push_undo();
            store.bundle.vocab.remove(idx);
            state.notice = Some((format!("已删除词汇 `{id}`"), false));
        }
    }
}

fn show_expressions_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    query: &str,
    state: &mut ResourcesState,
    undo_pushed: &mut bool,
) {
    let mut delete_idx: Option<usize> = None;
    ScrollArea::both()
        .id_salt("expr_table_scroll")
        .show(ui, |ui| {
            egui::Grid::new("expr_grid")
                .striped(true)
                .num_columns(6)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("选");
                    ui.strong("ID");
                    ui.strong("表达");
                    ui.strong("释义");
                    ui.strong("等级");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, e) in store.bundle.expressions.iter_mut().enumerate() {
                        if !query.is_empty()
                            && !e.id.to_lowercase().contains(query)
                            && !e.term.to_lowercase().contains(query)
                            && !e.translation.to_lowercase().contains(query)
                        {
                            continue;
                        }
                        let mut sel = state.selected_ids.contains(&e.id);
                        if ui.checkbox(&mut sel, "").changed() {
                            if sel {
                                state.selected_ids.insert(e.id.clone());
                            } else {
                                state.selected_ids.remove(&e.id);
                            }
                        }
                        ui.monospace(&e.id);
                        ui.add(TextEdit::singleline(&mut e.term).desired_width(220.0));
                        ui.add(TextEdit::singleline(&mut e.translation).desired_width(220.0));
                        let mut lvl = e.level.clone().unwrap_or_default();
                        if ui.add(TextEdit::singleline(&mut lvl).desired_width(60.0)).changed() {
                            e.level = if lvl.trim().is_empty() { None } else { Some(lvl) };
                        }
                        if ui.small_button("🗑").clicked() {
                            delete_idx = Some(idx);
                        }
                        ui.end_row();
                    }
                });
        });

    if let Some(idx) = delete_idx {
        let id = store.bundle.expressions[idx].id.clone();
        let refs = store
            .bundle
            .find_resource_references(ResourceKind::Expression, &id);
        if !refs.is_empty() {
            state.notice = Some((
                format!("无法删除表达 `{id}`：仍被 {} 处引用", refs.len()),
                true,
            ));
        } else {
            *undo_pushed = true;
            store.push_undo();
            store.bundle.expressions.remove(idx);
            state.notice = Some((format!("已删除表达 `{id}`"), false));
        }
    }
}

fn show_grammar_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    query: &str,
    state: &mut ResourcesState,
    undo_pushed: &mut bool,
) {
    let mut delete_idx: Option<usize> = None;
    ScrollArea::both()
        .id_salt("grammar_table_scroll")
        .show(ui, |ui| {
            egui::Grid::new("grammar_grid")
                .striped(true)
                .num_columns(7)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("选");
                    ui.strong("ID");
                    ui.strong("标题");
                    ui.strong("简介");
                    ui.strong("等级");
                    ui.strong("配套练习");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, g) in store.bundle.grammar_points.iter_mut().enumerate() {
                        if !query.is_empty()
                            && !g.id.to_lowercase().contains(query)
                            && !g.title.to_lowercase().contains(query)
                            && !g.summary.to_lowercase().contains(query)
                        {
                            continue;
                        }
                        let mut sel = state.selected_ids.contains(&g.id);
                        if ui.checkbox(&mut sel, "").changed() {
                            if sel {
                                state.selected_ids.insert(g.id.clone());
                            } else {
                                state.selected_ids.remove(&g.id);
                            }
                        }
                        ui.monospace(&g.id);
                        ui.add(TextEdit::singleline(&mut g.title).desired_width(180.0));
                        ui.add(TextEdit::singleline(&mut g.summary).desired_width(240.0));
                        let mut lvl = g.level.clone().unwrap_or_default();
                        if ui.add(TextEdit::singleline(&mut lvl).desired_width(56.0)).changed() {
                            g.level = if lvl.trim().is_empty() { None } else { Some(lvl) };
                        }
                        let pcount = g
                            .extra
                            .get("practiceItems")
                            .and_then(Value::as_array)
                            .map(Vec::len)
                            .unwrap_or(0);
                        if ui
                            .small_button(format!("✏ 编辑练习 ({pcount})"))
                            .clicked()
                        {
                            state.practice_editor_grammar_id = Some(g.id.clone());
                        }
                        if ui.small_button("🗑").clicked() {
                            delete_idx = Some(idx);
                        }
                        ui.end_row();
                    }
                });
        });

    if let Some(idx) = delete_idx {
        let id = store.bundle.grammar_points[idx].id.clone();
        let refs = store
            .bundle
            .find_resource_references(ResourceKind::GrammarPoint, &id);
        if !refs.is_empty() {
            state.notice = Some((
                format!("无法删除语法点 `{id}`：仍被 {} 处引用", refs.len()),
                true,
            ));
        } else {
            *undo_pushed = true;
            store.push_undo();
            store.bundle.grammar_points.remove(idx);
            state.notice = Some((format!("已删除语法点 `{id}`"), false));
        }
    }
}
