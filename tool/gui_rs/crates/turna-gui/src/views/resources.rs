//! Resource Editor view: vocab, expressions, grammar_points tables + full columns
//! (pos, tags, audioAsset picker+preview, introducedInLessonId, learningGoal, practiceItems dialog),
//! multi-select batch delete, CSV/resource-pack merge-vs-replace, full dedupe/conflict dialog, and Git Library tab.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use egui::{ComboBox, RichText, ScrollArea, TextEdit, Ui};
use serde_json::Value;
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
use crate::media_player::show_audio_preview_bar_for_lang;
use crate::settings::AppSettings;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{primary_button, segmented_tabs};
use crate::views::editor::show_interaction_item_editor;
use crate::views::git_library::{show_git_library_view, GitLibraryAction, GitLibraryState};

const POS_CHOICES: &[(&str, &str)] = &[
    ("", "（无）"),
    ("noun", "名词 (noun)"),
    ("verb", "动词 (verb)"),
    ("adjective", "形容词 (adjective)"),
    ("adverb", "副词 (adverb)"),
    ("pronoun", "代词 (pronoun)"),
    ("preposition", "介词/后置词 (preposition)"),
    ("conjunction", "连词 (conjunction)"),
    ("interjection", "叹词 (interjection)"),
    ("numeral", "数词 (numeral)"),
    ("determiner", "限定词 (determiner)"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceTab {
    Vocab,
    Expressions,
    Grammar,
    GitLibrary,
}

#[derive(Debug, Clone)]
pub struct PendingReplaceDelete {
    pub kind: ResourceKind,
    pub target_id: String,
    pub references: Vec<String>,
    pub replacement_id: String,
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
    pub practice_add_type: InteractionType,
    pub pending_replace_delete: Option<PendingReplaceDelete>,
    pub git_state: GitLibraryState,
    undo_pending_base: Option<CourseBundle>,
    undo_last_touch: Option<Instant>,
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
            practice_add_type: InteractionType::MultipleChoice,
            pending_replace_delete: None,
            git_state: GitLibraryState::default(),
            undo_pending_base: None,
            undo_last_touch: None,
        }
    }
}

impl ResourcesState {
    pub fn reset_for_course_switch(&mut self) {
        self.selected_ids.clear();
        self.notice = None;
        self.audit_modal_open = false;
        self.practice_editor_grammar_id = None;
        self.pending_replace_delete = None;
        self.undo_pending_base = None;
        self.undo_last_touch = None;
    }
}

pub fn show_resources_view(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut ResourcesState,
    settings: &AppSettings,
    rt: &Runtime,
) -> GitLibraryAction {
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
        return show_git_library_view(ui, store, &mut state.git_state, settings, rt);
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
                                let (merged, touched) = turna_course_core::merge_vocab_csv_rows(
                                    &store.bundle.vocab,
                                    rows,
                                    false,
                                );
                                store.bundle.vocab = merged;
                                state.notice = Some((
                                    format!("导入词汇 CSV 成功：合并 {touched} 条（保留扩展字段）"),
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
            show_expressions_table(ui, store, &query, state, course_dir.as_deref(), &mut undo_pushed);
        }
        ResourceTab::Grammar => {
            show_grammar_table(ui, store, &query, state, &mut undo_pushed);
        }
        ResourceTab::GitLibrary => {}
    }

    // Grammar Point PracticeItems full 17-type editor modal (Esc closes)
    if let Some(gp_id) = state.practice_editor_grammar_id.clone() {
        let mut open = true;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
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
        let cdir = store.course_dir.clone();
        let mut media_err: Option<String> = None;

        egui::Window::new(format!("语法点配套练习 ({gp_id} · 全 17 题型完整表单)"))
            .open(&mut open)
            .default_size([760.0, 520.0])
            .resizable(true)
            .show(ui.ctx(), |ui| {
                if let Some(gp) = store
                    .bundle
                    .grammar_points
                    .iter_mut()
                    .find(|g| g.id == gp_id)
                {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(format!("语法点：{}", gp.title));
                        ComboBox::from_id_salt("gp_practice_add_type")
                            .selected_text(format!(
                                "{} ({})",
                                state.practice_add_type.label(),
                                state.practice_add_type.as_str()
                            ))
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for it in InteractionType::ALL {
                                    ui.selectable_value(
                                        &mut state.practice_add_type,
                                        *it,
                                        format!("{} ({})", it.label(), it.as_str()),
                                    );
                                }
                            });
                        if ui.small_button("+ 新增题项").clicked() {
                            gp.practice_items.push(state.practice_add_type.default_item_json());
                        }
                    });
                    ui.separator();
                    ScrollArea::vertical()
                        .id_salt("gp_practice_scroll")
                        .show(ui, |ui| {
                            let list = &mut gp.practice_items;
                            let len = list.len();
                            if !list.is_empty() {
                                let mut rm = None;
                                let mut swap_pair = None;
                                for (idx, item) in list.iter_mut().enumerate() {
                                    let rt = item
                                        .get("runtimeType")
                                        .and_then(Value::as_str)
                                        .unwrap_or("item")
                                        .to_string();
                                    let rt_lbl = InteractionType::from_str_opt(&rt)
                                        .map(|t| t.label())
                                        .unwrap_or(rt.as_str());
                                    egui::Frame::group(ui.style()).show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.colored_label(
                                                BRAND_TEAL,
                                                format!("#{} [{rt_lbl}]", idx + 1),
                                            );
                                            if idx > 0 && ui.small_button("↑").clicked() {
                                                swap_pair = Some((idx - 1, idx));
                                            }
                                            if idx + 1 < len && ui.small_button("↓").clicked() {
                                                swap_pair = Some((idx, idx + 1));
                                            }
                                            if ui.small_button("删").clicked() {
                                                rm = Some(idx);
                                            }
                                        });
                                        let _ = show_interaction_item_editor(
                                            ui,
                                            item,
                                            &vocab_opts,
                                            &expr_opts,
                                            &grammar_opts,
                                            &format!("gp_{gp_id}_{idx}"),
                                            cdir.as_deref(),
                                            &mut media_err,
                                        );
                                    });
                                    ui.add_space(4.0);
                                }
                                if let Some((a, b)) = swap_pair {
                                    list.swap(a, b);
                                } else if let Some(i) = rm {
                                    list.remove(i);
                                }
                            } else {
                                ui.weak("暂无配套练习题，点击上方选择 17 种题型新增。");
                            }
                        });
                }
            });
        if let Some(err) = media_err {
            state.notice = Some((err, true));
        }
        if !open {
            state.practice_editor_grammar_id = None;
        }
    }

    // Reference-Replacement Delete Wizard Modal
    if let Some(mut wiz) = state.pending_replace_delete.clone() {
        let mut open = true;
        let mut close_now = false;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        let candidates: Vec<(String, String)> = match wiz.kind {
            ResourceKind::Vocab => store
                .bundle
                .vocab
                .iter()
                .filter(|v| v.id != wiz.target_id)
                .map(|v| (v.id.clone(), format!("{} — {} ({})", v.term, v.translation, v.id)))
                .collect(),
            ResourceKind::Expression => store
                .bundle
                .expressions
                .iter()
                .filter(|e| e.id != wiz.target_id)
                .map(|e| (e.id.clone(), format!("{} — {} ({})", e.term, e.translation, e.id)))
                .collect(),
            ResourceKind::GrammarPoint => store
                .bundle
                .grammar_points
                .iter()
                .filter(|g| g.id != wiz.target_id)
                .map(|g| (g.id.clone(), format!("{} ({})", g.title, g.id)))
                .collect(),
        };
        if wiz.replacement_id.is_empty() {
            if let Some((first_id, _)) = candidates.first() {
                wiz.replacement_id = first_id.clone();
            }
        }
        egui::Window::new("替换引用并删除资源")
            .open(&mut open)
            .default_size([520.0, 320.0])
            .resizable(true)
            .show(ui.ctx(), |ui| {
                ui.colored_label(
                    WARN_AMBER,
                    format!(
                        "资源 `{}` 仍被 {} 处引用，无法直接删除：",
                        wiz.target_id,
                        wiz.references.len()
                    ),
                );
                ScrollArea::vertical()
                    .id_salt("ref_del_list")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for r in wiz.references.iter().take(20) {
                            ui.monospace(r);
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("替换为:");
                    let cur_lbl = candidates
                        .iter()
                        .find(|(id, _)| id == &wiz.replacement_id)
                        .map(|(_, l)| l.as_str())
                        .unwrap_or("(无可用替换项)");
                    ComboBox::from_id_salt("replace_res_combo")
                        .selected_text(cur_lbl)
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            for (id, lbl) in &candidates {
                                ui.selectable_value(&mut wiz.replacement_id, id.clone(), lbl);
                            }
                        });
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !wiz.replacement_id.is_empty(),
                            egui::Button::new("替换全部引用并删除 (支持 Undo)"),
                        )
                        .clicked()
                    {
                        undo_pushed = true;
                        store.push_undo();
                        let replaced = rewrite_resource_id_across_bundle(
                            &mut store.bundle,
                            wiz.kind,
                            &wiz.target_id,
                            &wiz.replacement_id,
                        );
                        match wiz.kind {
                            ResourceKind::Vocab => {
                                store.bundle.vocab.retain(|v| v.id != wiz.target_id);
                            }
                            ResourceKind::Expression => {
                                store.bundle.expressions.retain(|e| e.id != wiz.target_id);
                            }
                            ResourceKind::GrammarPoint => {
                                store.bundle.grammar_points.retain(|g| g.id != wiz.target_id);
                            }
                        }
                        state.notice = Some((
                            format!(
                                "已将 {} 处引用由 `{}` 替换为 `{}` 并删除原资源",
                                replaced, wiz.target_id, wiz.replacement_id
                            ),
                            false,
                        ));
                        close_now = true;
                    }
                    if ui.button("取消").clicked() {
                        close_now = true;
                    }
                });
            });
        state.pending_replace_delete = if close_now || !open { None } else { Some(wiz) };
    }

    // Interactive Duplicate & Term Conflict Audit Modal
    if state.audit_modal_open {
        let mut open = true;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        let mut refresh_audit = false;
        egui::Window::new("重复词条与同词异译交互式处理")
            .open(&mut open)
            .default_size([660.0, 440.0])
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
                            ui.colored_label(SUCCESS_GREEN, "✓ 未检测到重复词条或释义冲突！");
                        }
                        if !state.last_duplicates.is_empty() {
                            ui.strong("重复词条:");
                            let dupes = state.last_duplicates.clone();
                            for d in &dupes {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(WARN_AMBER, format!("[{}] {}", d.table, d.term));
                                    ui.monospace(&d.id);
                                    ui.weak(format!("与 {} 重复", d.duplicate_in));
                                    if let Some(keep_id) = d.duplicate_in.split(':').nth(1) {
                                        if ui
                                            .small_button(format!("合并至 {keep_id} 并删除"))
                                            .clicked()
                                        {
                                            undo_pushed = true;
                                            store.push_undo();
                                            let kind = if d.table == "vocab" {
                                                ResourceKind::Vocab
                                            } else {
                                                ResourceKind::Expression
                                            };
                                            rewrite_resource_id_across_bundle(
                                                &mut store.bundle,
                                                kind,
                                                &d.id,
                                                keep_id,
                                            );
                                            if d.table == "vocab" {
                                                store.bundle.vocab.retain(|v| v.id != d.id);
                                            } else {
                                                store.bundle.expressions.retain(|e| e.id != d.id);
                                            }
                                            refresh_audit = true;
                                        }
                                    }
                                });
                            }
                            ui.add_space(8.0);
                        }
                        if !state.last_conflicts.is_empty() {
                            ui.strong("同词异译冲突:");
                            let conflicts = state.last_conflicts.clone();
                            for c in &conflicts {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(DANGER_RED, &c.term);
                                    ui.label(format!(
                                        "词汇({})={} vs 表达({})={}",
                                        c.vocab_id, c.vocab_translation, c.expr_id, c.expr_translation
                                    ));
                                    if ui.small_button("以词汇释义为准").clicked() {
                                        undo_pushed = true;
                                        store.push_undo();
                                        if let Some(e) = store
                                            .bundle
                                            .expressions
                                            .iter_mut()
                                            .find(|e| e.id == c.expr_id)
                                        {
                                            e.translation = c.vocab_translation.clone();
                                        }
                                        refresh_audit = true;
                                    }
                                    if ui.small_button("以表达释义为准").clicked() {
                                        undo_pushed = true;
                                        store.push_undo();
                                        if let Some(v) = store
                                            .bundle
                                            .vocab
                                            .iter_mut()
                                            .find(|v| v.id == c.vocab_id)
                                        {
                                            v.translation = c.expr_translation.clone();
                                        }
                                        refresh_audit = true;
                                    }
                                });
                            }
                        }
                    });
            });
        if refresh_audit {
            state.last_duplicates = detect_duplicates(&store.bundle);
            state.last_conflicts = detect_term_conflicts(&store.bundle);
        }
        if !open {
            state.audit_modal_open = false;
        }
    }

    if undo_pushed {
        state.undo_pending_base = None;
        state.undo_last_touch = None;
    } else if store.bundle != before {
        if state.undo_pending_base.is_none() {
            state.undo_pending_base = Some(before);
        }
        state.undo_last_touch = Some(Instant::now());
    } else if let Some(last) = state.undo_last_touch {
        if last.elapsed() >= Duration::from_millis(800) {
            if let Some(base) = state.undo_pending_base.take() {
                state.undo_last_touch = None;
                store.push_undo_if_changed(base);
            }
        }
    }
    GitLibraryAction::None
}

fn show_vocab_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    query: &str,
    state: &mut ResourcesState,
    course_dir: Option<&std::path::Path>,
    undo_pushed: &mut bool,
) {
    let lang = store.bundle.index.language.clone();
    let mut delete_idx: Option<usize> = None;
    ScrollArea::both()
        .id_salt("vocab_table_scroll")
        .show(ui, |ui| {
            egui::Grid::new("vocab_grid")
                .striped(true)
                .num_columns(11)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("选");
                    ui.strong("ID");
                    ui.strong("词条");
                    ui.strong("释义");
                    ui.strong("读音");
                    ui.strong("词性 (pos)");
                    ui.strong("等级");
                    ui.strong("标签 (tags)");
                    ui.strong("音频 (audioAsset)");
                    ui.strong("引入课 / 学习目标");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, v) in store.bundle.vocab.iter_mut().enumerate() {
                        let tags_str = v.tags.join(", ");
                        if !query.is_empty() {
                            let haystack = format!(
                                "{} {} {} {} {} {} {} {} {} {}",
                                v.id,
                                v.term,
                                v.translation,
                                v.pronunciation.as_deref().unwrap_or(""),
                                v.level.as_deref().unwrap_or(""),
                                tags_str,
                                v.extra.get("pos").and_then(Value::as_str).unwrap_or(""),
                                v.extra.get("audioAsset").and_then(Value::as_str).unwrap_or(""),
                                v.extra
                                    .get("introducedInLessonId")
                                    .and_then(Value::as_str)
                                    .unwrap_or(""),
                                v.extra
                                    .get("learningGoal")
                                    .and_then(Value::as_str)
                                    .unwrap_or(""),
                            )
                            .to_lowercase();
                            if !haystack.contains(query) {
                                continue;
                            }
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
                        ui.add(TextEdit::singleline(&mut v.term).desired_width(115.0));
                        ui.add(TextEdit::singleline(&mut v.translation).desired_width(125.0));

                        let mut pron = v.pronunciation.clone().unwrap_or_default();
                        if ui
                            .add(TextEdit::singleline(&mut pron).hint_text("音标/读音").desired_width(90.0))
                            .changed()
                        {
                            v.pronunciation = if pron.trim().is_empty() {
                                None
                            } else {
                                Some(pron)
                            };
                        }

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
                                    show_audio_preview_bar_for_lang(ui, course_dir, &lang, a);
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
                            let prev_goal = goal.clone();
                            ComboBox::from_id_salt(format!("vocab_goal_{}", v.id))
                                .selected_text(match goal.as_str() {
                                    "recognition" => "认读 (recognition)",
                                    "production" => "产出 (production)",
                                    "" => "（默认）",
                                    other => other,
                                })
                                .width(105.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut goal, String::new(), "（默认）");
                                    ui.selectable_value(
                                        &mut goal,
                                        "recognition".to_string(),
                                        "认读 (recognition)",
                                    );
                                    ui.selectable_value(
                                        &mut goal,
                                        "production".to_string(),
                                        "产出 (production)",
                                    );
                                });
                            if goal != prev_goal {
                                if goal.is_empty() {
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
            state.pending_replace_delete = Some(PendingReplaceDelete {
                kind: ResourceKind::Vocab,
                target_id: id,
                references: refs,
                replacement_id: String::new(),
            });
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
    course_dir: Option<&std::path::Path>,
    undo_pushed: &mut bool,
) {
    let lang = store.bundle.index.language.clone();
    let mut delete_idx: Option<usize> = None;
    ScrollArea::both()
        .id_salt("expr_table_scroll")
        .show(ui, |ui| {
            egui::Grid::new("expr_grid")
                .striped(true)
                .num_columns(11)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("选");
                    ui.strong("ID");
                    ui.strong("表达");
                    ui.strong("释义");
                    ui.strong("读音");
                    ui.strong("等级");
                    ui.strong("标签 (tags)");
                    ui.strong("音频 (audioAsset)");
                    ui.strong("引入课 ID");
                    ui.strong("学习目标");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, e) in store.bundle.expressions.iter_mut().enumerate() {
                        let tags_str = e.tags.join(", ");
                        if !query.is_empty() {
                            let haystack = format!(
                                "{} {} {} {} {} {} {} {} {}",
                                e.id,
                                e.term,
                                e.translation,
                                e.pronunciation.as_deref().unwrap_or(""),
                                e.level.as_deref().unwrap_or(""),
                                tags_str,
                                e.extra.get("audioAsset").and_then(Value::as_str).unwrap_or(""),
                                e.extra
                                    .get("introducedInLessonId")
                                    .and_then(Value::as_str)
                                    .unwrap_or(""),
                                e.extra
                                    .get("learningGoal")
                                    .and_then(Value::as_str)
                                    .unwrap_or(""),
                            )
                            .to_lowercase();
                            if !haystack.contains(query) {
                                continue;
                            }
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
                        ui.add(TextEdit::singleline(&mut e.term).desired_width(160.0));
                        ui.add(TextEdit::singleline(&mut e.translation).desired_width(160.0));
                        let mut pron = e.pronunciation.clone().unwrap_or_default();
                        if ui
                            .add(TextEdit::singleline(&mut pron).hint_text("读音").desired_width(90.0))
                            .changed()
                        {
                            e.pronunciation = if pron.trim().is_empty() {
                                None
                            } else {
                                Some(pron)
                            };
                        }
                        let mut lvl = e.level.clone().unwrap_or_default();
                        if ui.add(TextEdit::singleline(&mut lvl).desired_width(48.0)).changed() {
                            e.level = if lvl.trim().is_empty() { None } else { Some(lvl) };
                        }
                        let mut tags_edit = tags_str;
                        if ui.add(TextEdit::singleline(&mut tags_edit).desired_width(100.0)).changed() {
                            e.tags = tags_edit
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                        }
                        ui.horizontal(|ui| {
                            let mut audio = e
                                .extra
                                .get("audioAsset")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if ui.add(TextEdit::singleline(&mut audio).desired_width(95.0)).changed() {
                                if audio.trim().is_empty() {
                                    e.extra.remove("audioAsset");
                                } else {
                                    e.extra
                                        .insert("audioAsset".to_string(), Value::String(audio));
                                }
                            }
                            if ui.small_button("选音频").clicked() {
                                if let Ok(Some(rel)) =
                                    pick_course_media_file(course_dir, MediaKind::Audio, Some("audio"))
                                {
                                    e.extra.insert("audioAsset".to_string(), Value::String(rel));
                                }
                            }
                            if let Some(a) = e.extra.get("audioAsset").and_then(Value::as_str) {
                                if !a.is_empty() {
                                    show_audio_preview_bar_for_lang(ui, course_dir, &lang, a);
                                }
                            }
                        });
                        let mut intro = e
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
                                e.extra.remove("introducedInLessonId");
                            } else {
                                e.extra.insert(
                                    "introducedInLessonId".to_string(),
                                    Value::String(intro),
                                );
                            }
                        }
                        let mut goal = e
                            .extra
                            .get("learningGoal")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let prev_goal = goal.clone();
                        ComboBox::from_id_salt(format!("expr_goal_{}", e.id))
                            .selected_text(match goal.as_str() {
                                "recognition" => "认读 (recognition)",
                                "production" => "产出 (production)",
                                _ => "（默认）",
                            })
                            .width(105.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut goal, String::new(), "（默认）");
                                ui.selectable_value(
                                    &mut goal,
                                    "recognition".to_string(),
                                    "认读 (recognition)",
                                );
                                ui.selectable_value(
                                    &mut goal,
                                    "production".to_string(),
                                    "产出 (production)",
                                );
                            });
                        if goal != prev_goal {
                            if goal.is_empty() {
                                e.extra.remove("learningGoal");
                            } else {
                                e.extra
                                    .insert("learningGoal".to_string(), Value::String(goal));
                            }
                        }
                        if ui.small_button("删").clicked() {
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
            state.pending_replace_delete = Some(PendingReplaceDelete {
                kind: ResourceKind::Expression,
                target_id: id,
                references: refs,
                replacement_id: String::new(),
            });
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
                .num_columns(9)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("选");
                    ui.strong("ID");
                    ui.strong("标题");
                    ui.strong("语法说明 (explanation)");
                    ui.strong("等级");
                    ui.strong("关联表达 ID");
                    ui.strong("例句 ID");
                    ui.strong("配套练习");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, g) in store.bundle.grammar_points.iter_mut().enumerate() {
                        if !query.is_empty() {
                            let haystack = format!(
                                "{} {} {} {} {} {}",
                                g.id,
                                g.title,
                                g.explanation,
                                g.level.as_deref().unwrap_or(""),
                                g.example_expression_ids.join(" "),
                                g.example_sentence_ids.join(" "),
                            )
                            .to_lowercase();
                            if !haystack.contains(query) {
                                continue;
                            }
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
                        ui.add(TextEdit::singleline(&mut g.title).desired_width(150.0));
                        ui.add(TextEdit::singleline(&mut g.explanation).desired_width(210.0));
                        let mut lvl = g.level.clone().unwrap_or_default();
                        if ui.add(TextEdit::singleline(&mut lvl).desired_width(50.0)).changed() {
                            g.level = if lvl.trim().is_empty() { None } else { Some(lvl) };
                        }
                        let mut ex_expr = g.example_expression_ids.join(", ");
                        if ui
                            .add(TextEdit::singleline(&mut ex_expr).hint_text("逗号分隔").desired_width(110.0))
                            .changed()
                        {
                            g.example_expression_ids = ex_expr
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                        }
                        let mut ex_sent = g.example_sentence_ids.join(", ");
                        if ui
                            .add(TextEdit::singleline(&mut ex_sent).hint_text("逗号分隔").desired_width(110.0))
                            .changed()
                        {
                            g.example_sentence_ids = ex_sent
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .collect();
                        }
                        let pcount = g.practice_items.len();
                        if ui
                            .small_button(format!("编辑练习 ({pcount})"))
                            .clicked()
                        {
                            state.practice_editor_grammar_id = Some(g.id.clone());
                        }
                        if ui.small_button("删").clicked() {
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
            state.pending_replace_delete = Some(PendingReplaceDelete {
                kind: ResourceKind::GrammarPoint,
                target_id: id,
                references: refs,
                replacement_id: String::new(),
            });
        } else {
            *undo_pushed = true;
            store.push_undo();
            store.bundle.grammar_points.remove(idx);
            state.notice = Some((format!("已删除语法点 `{id}`"), false));
        }
    }
}

fn rewrite_resource_id_across_bundle(
    bundle: &mut CourseBundle,
    kind: ResourceKind,
    old_id: &str,
    new_id: &str,
) -> usize {
    let mut count = 0usize;
    let keys: &[&str] = match kind {
        ResourceKind::Vocab => &["wordId", "linkedWordIds", "targetWordIds"],
        ResourceKind::Expression => &["expressionId", "linkedExpressionIds", "targetExpressionIds"],
        ResourceKind::GrammarPoint => {
            &["grammarPointId", "linkedGrammarPointIds", "targetGrammarPointIds"]
        }
    };
    fn rewrite_val(val: &mut Value, keys: &[&str], old_id: &str, new_id: &str, count: &mut usize) {
        match val {
            Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    if keys.contains(&k.as_str()) {
                        match v {
                            Value::String(s) if s == old_id => {
                                *s = new_id.to_string();
                                *count += 1;
                            }
                            Value::Array(arr) => {
                                for el in arr.iter_mut() {
                                    if let Value::String(s) = el {
                                        if s == old_id {
                                            *s = new_id.to_string();
                                            *count += 1;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else if k == "wordFormMap" {
                        if let Value::Object(wfm) = v {
                            for target in wfm.values_mut() {
                                if let Value::String(s) = target {
                                    if s == old_id {
                                        *s = new_id.to_string();
                                        *count += 1;
                                    }
                                }
                            }
                        }
                    } else {
                        rewrite_val(v, keys, old_id, new_id, count);
                    }
                }
            }
            Value::Array(arr) => {
                for el in arr.iter_mut() {
                    rewrite_val(el, keys, old_id, new_id, count);
                }
            }
            _ => {}
        }
    }
    for sec in &mut bundle.sections {
        for u in &mut sec.units {
            for l in &mut u.lessons {
                for v in l.content.values_mut() {
                    rewrite_val(v, keys, old_id, new_id, &mut count);
                }
            }
        }
    }
    count
}
