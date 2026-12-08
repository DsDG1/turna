//! Resource Editor view: vocab, expressions, grammar_points tables + reference check + CSV exchange.

use egui::{Color32, ScrollArea, TextEdit, Ui};
use turna_course_core::{
    detect_duplicates, detect_term_conflicts, export_expressions_csv, export_grammar_csv,
    export_resource_pack, export_vocab_csv, import_expressions_csv, import_grammar_csv,
    import_resource_pack, import_vocab_csv, CourseBundle, CourseStore, ExpressionEntry,
    GrammarPoint, ResourceKind, VocabEntry,
};

use crate::theme::WARN_AMBER;
use crate::views::git_library::{show_git_library_view, GitLibraryState};
use tokio::runtime::Runtime;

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
    pub git_state: GitLibraryState,
}

impl Default for ResourcesState {
    fn default() -> Self {
        Self {
            tab: ResourceTab::Vocab,
            search: String::new(),
            notice: None,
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
    ui.horizontal(|ui| {
        ui.heading("📚 语言资源库");
        ui.separator();
        ui.selectable_value(
            &mut state.tab,
            ResourceTab::Vocab,
            format!("词汇 ({})", store.bundle.vocab.len()),
        );
        ui.selectable_value(
            &mut state.tab,
            ResourceTab::Expressions,
            format!("常用表达 ({})", store.bundle.expressions.len()),
        );
        ui.selectable_value(
            &mut state.tab,
            ResourceTab::Grammar,
            format!("语法点 ({})", store.bundle.grammar_points.len()),
        );
        ui.selectable_value(
            &mut state.tab,
            ResourceTab::GitLibrary,
            "🔗 Git 资源库",
        );
    });
    ui.separator();

    if state.tab == ResourceTab::GitLibrary {
        show_git_library_view(ui, store, &mut state.git_state, rt);
        return;
    }

    ui.horizontal(|ui| {
        ui.label("🔍 跨表搜索:");
        ui.add(
            TextEdit::singleline(&mut state.search)
                .hint_text("按 ID / 词条 / 翻译过滤...")
                .desired_width(260.0),
        );
        if ui.button("➕ 新增条目").clicked() {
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

        ui.separator();
        match state.tab {
            ResourceTab::Vocab => {
                if ui.button("📤 导出词汇 CSV").clicked() {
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
                            Err(e) => {
                                state.notice = Some((format!("导出失败: {e}"), true));
                            }
                        }
                    }
                }
                if ui.button("📥 导入词汇 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                    {
                        match import_vocab_csv(&path) {
                            Ok(rows) => {
                                store.push_undo();
                                let mut added = 0usize;
                                let mut updated = 0usize;
                                for row in rows {
                                    if let Some(existing) =
                                        store.bundle.vocab.iter_mut().find(|v| v.id == row.id)
                                    {
                                        existing.term = row.term;
                                        existing.translation = row.translation;
                                        existing.pronunciation = row.pronunciation;
                                        existing.level = row.level;
                                        existing.tags = row.tags;
                                        updated += 1;
                                    } else {
                                        store.bundle.vocab.push(row);
                                        added += 1;
                                    }
                                }
                                state.notice = Some((
                                    format!("词汇 CSV 导入完成：新增 {added} 条，更新 {updated} 条"),
                                    false,
                                ));
                            }
                            Err(e) => {
                                state.notice = Some((format!("CSV 导入失败: {e}"), true));
                            }
                        }
                    }
                }
            }
            ResourceTab::Expressions => {
                if ui.button("📤 导出表达 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("expressions.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                    {
                        match export_expressions_csv(&store.bundle.expressions, &path) {
                            Ok(()) => {
                                state.notice =
                                    Some((format!("已导出表达 CSV: {}", path.display()), false));
                            }
                            Err(e) => state.notice = Some((format!("导出失败: {e}"), true)),
                        }
                    }
                }
                if ui.button("📥 导入表达 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                    {
                        match import_expressions_csv(&store.bundle.expressions, &path) {
                            Ok((merged, touched)) => {
                                store.push_undo();
                                store.bundle.expressions = merged;
                                state.notice = Some((format!("表达 CSV 导入完成：处理 {touched} 条"), false));
                            }
                            Err(e) => state.notice = Some((format!("导入失败: {e}"), true)),
                        }
                    }
                }
            }
            ResourceTab::Grammar => {
                if ui.button("📤 导出语法 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("grammar_points.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                    {
                        match export_grammar_csv(&store.bundle.grammar_points, &path) {
                            Ok(()) => {
                                state.notice =
                                    Some((format!("已导出语法 CSV: {}", path.display()), false));
                            }
                            Err(e) => state.notice = Some((format!("导出失败: {e}"), true)),
                        }
                    }
                }
                if ui.button("📥 导入语法 CSV").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                    {
                        match import_grammar_csv(&store.bundle.grammar_points, &path) {
                            Ok((merged, touched)) => {
                                store.push_undo();
                                store.bundle.grammar_points = merged;
                                state.notice = Some((format!("语法 CSV 导入完成：处理 {touched} 条"), false));
                            }
                            Err(e) => state.notice = Some((format!("导入失败: {e}"), true)),
                        }
                    }
                }
            }
            ResourceTab::GitLibrary => {}
        }

        ui.separator();
        if ui.button("🔎 查重/冲突").clicked() {
            let dupes = detect_duplicates(&store.bundle);
            let conflicts = detect_term_conflicts(&store.bundle);
            if dupes.is_empty() && conflicts.is_empty() {
                state.notice = Some(("✓ 未发现跨表重复词条或释义冲突".to_string(), false));
            } else {
                let sample: Vec<String> = dupes
                    .iter()
                    .take(5)
                    .map(|d| format!("{} ({} ↔ {})", d.term, d.table, d.duplicate_in))
                    .collect();
                state.notice = Some((
                    format!(
                        "发现 {} 条重复、{} 对释义冲突{}",
                        dupes.len(),
                        conflicts.len(),
                        if sample.is_empty() {
                            String::new()
                        } else {
                            format!("：{}", sample.join("；"))
                        }
                    ),
                    true,
                ));
            }
        }
        if ui.button("📦 导出资源包").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_file_name("turna-resource-pack.json")
                .add_filter("JSON", &["json"])
                .save_file()
            {
                match export_resource_pack(&store.bundle, &path) {
                    Ok(()) => {
                        state.notice = Some((format!("已导出资源包: {}", path.display()), false));
                    }
                    Err(e) => state.notice = Some((format!("导出资源包失败: {e}"), true)),
                }
            }
        }
        if ui.button("📦 导入资源包").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
            {
                store.push_undo();
                match import_resource_pack(&mut store.bundle, &path, false) {
                    Ok(c) => {
                        state.notice = Some((
                            format!(
                                "已合并资源包：词汇 +{}，表达 +{}，语法 +{}",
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

    if let Some((msg, is_warn)) = &state.notice {
        ui.add_space(4.0);
        ui.colored_label(
            if *is_warn { WARN_AMBER } else { Color32::LIGHT_GREEN },
            msg,
        );
    }

    ui.add_space(6.0);
    let q = state.search.trim().to_lowercase();

    ScrollArea::vertical()
        .id_salt("resources_table_scroll")
        .show(ui, |ui| match state.tab {
            ResourceTab::Vocab => show_vocab_table(ui, store, &q, &mut state.notice),
            ResourceTab::Expressions => show_expressions_table(ui, store, &q, &mut state.notice),
            ResourceTab::Grammar => show_grammar_table(ui, store, &q, &mut state.notice),
            ResourceTab::GitLibrary => {}
        });
}

fn show_vocab_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    q: &str,
    notice: &mut Option<(String, bool)>,
) {
    let mut delete_idx: Option<usize> = None;
    egui::Grid::new("vocab_grid")
        .striped(true)
        .num_columns(6)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.strong("ID");
            ui.strong("词条 (term)");
            ui.strong("翻译 (translation)");
            ui.strong("读音");
            ui.strong("等级");
            ui.strong("操作");
            ui.end_row();

            for (idx, item) in store.bundle.vocab.iter_mut().enumerate() {
                if !q.is_empty()
                    && !item.id.to_lowercase().contains(q)
                    && !item.term.to_lowercase().contains(q)
                    && !item.translation.to_lowercase().contains(q)
                {
                    continue;
                }
                ui.monospace(&item.id);
                ui.add(TextEdit::singleline(&mut item.term).desired_width(180.0));
                ui.add(TextEdit::singleline(&mut item.translation).desired_width(200.0));
                let mut pron = item.pronunciation.clone().unwrap_or_default();
                if ui
                    .add(TextEdit::singleline(&mut pron).desired_width(120.0))
                    .changed()
                {
                    item.pronunciation = if pron.is_empty() { None } else { Some(pron) };
                }
                let mut lvl = item.level.clone().unwrap_or_default();
                if ui
                    .add(TextEdit::singleline(&mut lvl).desired_width(60.0))
                    .changed()
                {
                    item.level = if lvl.is_empty() { None } else { Some(lvl) };
                }
                if ui.small_button("🗑").on_hover_text("删除词汇").clicked() {
                    delete_idx = Some(idx);
                }
                ui.end_row();
            }
        });

    if let Some(idx) = delete_idx {
        let id = store.bundle.vocab[idx].id.clone();
        let refs = store
            .bundle
            .find_resource_references(ResourceKind::Vocab, &id);
        if !refs.is_empty() {
            *notice = Some((
                format!(
                    "拒绝删除词汇 `{id}`：仍被 {} 个课时引用 ({})",
                    refs.len(),
                    refs.join(", ")
                ),
                true,
            ));
        } else {
            store.push_undo();
            store.bundle.vocab.remove(idx);
            *notice = Some((format!("已删除词汇 `{id}`"), false));
        }
    }
}

fn show_expressions_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    q: &str,
    notice: &mut Option<(String, bool)>,
) {
    let mut delete_idx: Option<usize> = None;
    egui::Grid::new("expr_grid")
        .striped(true)
        .num_columns(5)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.strong("ID");
            ui.strong("表达 (term)");
            ui.strong("翻译 (translation)");
            ui.strong("等级");
            ui.strong("操作");
            ui.end_row();

            for (idx, item) in store.bundle.expressions.iter_mut().enumerate() {
                if !q.is_empty()
                    && !item.id.to_lowercase().contains(q)
                    && !item.term.to_lowercase().contains(q)
                    && !item.translation.to_lowercase().contains(q)
                {
                    continue;
                }
                ui.monospace(&item.id);
                ui.add(TextEdit::singleline(&mut item.term).desired_width(220.0));
                ui.add(TextEdit::singleline(&mut item.translation).desired_width(240.0));
                let mut lvl = item.level.clone().unwrap_or_default();
                if ui
                    .add(TextEdit::singleline(&mut lvl).desired_width(60.0))
                    .changed()
                {
                    item.level = if lvl.is_empty() { None } else { Some(lvl) };
                }
                if ui.small_button("🗑").clicked() {
                    delete_idx = Some(idx);
                }
                ui.end_row();
            }
        });

    if let Some(idx) = delete_idx {
        let id = store.bundle.expressions[idx].id.clone();
        let refs = store
            .bundle
            .find_resource_references(ResourceKind::Expression, &id);
        if !refs.is_empty() {
            *notice = Some((
                format!(
                    "拒绝删除表达 `{id}`：仍被 {} 个课时引用 ({})",
                    refs.len(),
                    refs.join(", ")
                ),
                true,
            ));
        } else {
            store.push_undo();
            store.bundle.expressions.remove(idx);
            *notice = Some((format!("已删除表达 `{id}`"), false));
        }
    }
}

fn show_grammar_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    q: &str,
    notice: &mut Option<(String, bool)>,
) {
    let mut delete_idx: Option<usize> = None;
    egui::Grid::new("grammar_grid")
        .striped(true)
        .num_columns(5)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.strong("ID");
            ui.strong("标题 (title)");
            ui.strong("摘要 (summary)");
            ui.strong("等级");
            ui.strong("操作");
            ui.end_row();

            for (idx, item) in store.bundle.grammar_points.iter_mut().enumerate() {
                if !q.is_empty()
                    && !item.id.to_lowercase().contains(q)
                    && !item.title.to_lowercase().contains(q)
                    && !item.summary.to_lowercase().contains(q)
                {
                    continue;
                }
                ui.monospace(&item.id);
                ui.add(TextEdit::singleline(&mut item.title).desired_width(200.0));
                ui.add(TextEdit::singleline(&mut item.summary).desired_width(280.0));
                let mut lvl = item.level.clone().unwrap_or_default();
                if ui
                    .add(TextEdit::singleline(&mut lvl).desired_width(60.0))
                    .changed()
                {
                    item.level = if lvl.is_empty() { None } else { Some(lvl) };
                }
                if ui.small_button("🗑").clicked() {
                    delete_idx = Some(idx);
                }
                ui.end_row();
            }
        });

    if let Some(idx) = delete_idx {
        let id = store.bundle.grammar_points[idx].id.clone();
        let refs = store
            .bundle
            .find_resource_references(ResourceKind::GrammarPoint, &id);
        if !refs.is_empty() {
            *notice = Some((
                format!(
                    "拒绝删除语法点 `{id}`：仍被 {} 个课时引用 ({})",
                    refs.len(),
                    refs.join(", ")
                ),
                true,
            ));
        } else {
            store.push_undo();
            store.bundle.grammar_points.remove(idx);
            *notice = Some((format!("已删除语法点 `{id}`"), false));
        }
    }
}
