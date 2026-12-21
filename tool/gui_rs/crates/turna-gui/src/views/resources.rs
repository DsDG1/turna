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
use crate::ui_kit::{
    clamped_width, danger_button, inset_panel, pane_header, primary_button, responsive_window,
    secondary_button, segmented_tabs, soft_badge,
};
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

enum PendingResourceRowUndo {
    Vocab {
        idx: usize,
        entry: VocabEntry,
        base_rev: u64,
    },
    Expr {
        idx: usize,
        entry: ExpressionEntry,
        base_rev: u64,
    },
    Grammar {
        idx: usize,
        entry: GrammarPoint,
        base_rev: u64,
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

fn vocab_haystack(v: &VocabEntry) -> String {
    let mut s = String::with_capacity(
        v.id.len() + v.term.len() + v.translation.len() + 32,
    );
    s.push_str(&v.id);
    s.push('\n');
    s.push_str(&v.term);
    s.push('\n');
    s.push_str(&v.translation);
    if let Some(p) = &v.pronunciation {
        s.push('\n');
        s.push_str(p);
    }
    if let Some(l) = &v.level {
        s.push('\n');
        s.push_str(l);
    }
    for t in &v.tags {
        s.push('\n');
        s.push_str(t);
    }
    for key in ["pos", "audioAsset", "introducedInLessonId", "learningGoal"] {
        if let Some(val) = v.extra.get(key).and_then(Value::as_str) {
            s.push('\n');
            s.push_str(val);
        }
    }
    s.to_lowercase()
}

fn expr_haystack(e: &ExpressionEntry) -> String {
    let mut s = String::with_capacity(
        e.id.len() + e.term.len() + e.translation.len() + 32,
    );
    s.push_str(&e.id);
    s.push('\n');
    s.push_str(&e.term);
    s.push('\n');
    s.push_str(&e.translation);
    if let Some(p) = &e.pronunciation {
        s.push('\n');
        s.push_str(p);
    }
    if let Some(l) = &e.level {
        s.push('\n');
        s.push_str(l);
    }
    for t in &e.tags {
        s.push('\n');
        s.push_str(t);
    }
    for key in ["audioAsset", "introducedInLessonId", "learningGoal"] {
        if let Some(val) = e.extra.get(key).and_then(Value::as_str) {
            s.push('\n');
            s.push_str(val);
        }
    }
    s.to_lowercase()
}

fn grammar_haystack(g: &GrammarPoint) -> String {
    let mut s = String::with_capacity(g.id.len() + g.title.len() + g.explanation.len() + 32);
    s.push_str(&g.id);
    s.push('\n');
    s.push_str(&g.title);
    s.push('\n');
    s.push_str(&g.explanation);
    if let Some(l) = &g.level {
        s.push('\n');
        s.push_str(l);
    }
    for ex in &g.example_expression_ids {
        s.push('\n');
        s.push_str(ex);
    }
    for ex in &g.example_sentence_ids {
        s.push('\n');
        s.push_str(ex);
    }
    s.to_lowercase()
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
    pending_row_undo: Option<PendingResourceRowUndo>,
    undo_last_touch: Option<Instant>,
    // Pre-lowercased per-tab search haystacks (incrementally updated on single-row edit)
    vocab_haystacks_rev: Option<u64>,
    vocab_haystacks: Vec<String>,
    expr_haystacks_rev: Option<u64>,
    expr_haystacks: Vec<String>,
    grammar_haystacks_rev: Option<u64>,
    grammar_haystacks: Vec<String>,
    // Cached lowercased query & filtered row indices (zero per-frame allocs)
    cached_query_raw: String,
    cached_query_low: String,
    filter_cache_valid: bool,
    filter_cache_rev: u64,
    filter_cache_tab: ResourceTab,
    filter_cache_query: String,
    filtered_indices: Vec<usize>,
    // Cached modal dropdown options keyed by resources_revision
    cached_opts_rev: Option<u64>,
    cached_vocab_opts: Vec<(String, String)>,
    cached_expr_opts: Vec<(String, String)>,
    cached_grammar_opts: Vec<(String, String)>,
    // Replacement picker search state
    replace_picker_search: String,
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
            pending_row_undo: None,
            undo_last_touch: None,
            vocab_haystacks_rev: None,
            vocab_haystacks: Vec::new(),
            expr_haystacks_rev: None,
            expr_haystacks: Vec::new(),
            grammar_haystacks_rev: None,
            grammar_haystacks: Vec::new(),
            cached_query_raw: String::new(),
            cached_query_low: String::new(),
            filter_cache_valid: false,
            filter_cache_rev: 0,
            filter_cache_tab: ResourceTab::Vocab,
            filter_cache_query: String::new(),
            filtered_indices: Vec::new(),
            cached_opts_rev: None,
            cached_vocab_opts: Vec::new(),
            cached_expr_opts: Vec::new(),
            cached_grammar_opts: Vec::new(),
            replace_picker_search: String::new(),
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
        self.pending_row_undo = None;
        self.undo_last_touch = None;
        self.vocab_haystacks_rev = None;
        self.vocab_haystacks.clear();
        self.expr_haystacks_rev = None;
        self.expr_haystacks.clear();
        self.grammar_haystacks_rev = None;
        self.grammar_haystacks.clear();
        self.filter_cache_valid = false;
        self.filtered_indices.clear();
        self.cached_opts_rev = None;
        self.cached_vocab_opts.clear();
        self.cached_expr_opts.clear();
        self.cached_grammar_opts.clear();
        self.replace_picker_search.clear();
        self.git_state.reset_for_course_switch();
    }

    fn flush_pending_row_undo(&mut self, store: &mut CourseStore) {
        if let Some(pending) = self.pending_row_undo.take() {
            self.undo_last_touch = None;
            match pending {
                PendingResourceRowUndo::Vocab {
                    idx,
                    entry,
                    base_rev,
                } => store.push_vocab_row_undo(idx, entry, Some(base_rev)),
                PendingResourceRowUndo::Expr {
                    idx,
                    entry,
                    base_rev,
                } => store.push_expr_row_undo(idx, entry, Some(base_rev)),
                PendingResourceRowUndo::Grammar {
                    idx,
                    entry,
                    base_rev,
                } => store.push_grammar_row_undo(idx, entry, Some(base_rev)),
            }
        }
    }

    fn ensure_query_low(&mut self) {
        if self.cached_query_raw != self.search {
            self.cached_query_raw.clear();
            self.cached_query_raw.push_str(&self.search);
            self.cached_query_low = self.search.trim().to_lowercase();
        }
    }

    fn ensure_opts_cache(&mut self, store: &CourseStore) {
        let rev = store.resources_revision();
        if self.cached_opts_rev == Some(rev) {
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
        self.cached_opts_rev = Some(rev);
    }

    fn ensure_filtered_indices(&mut self, store: &CourseStore) {
        self.ensure_query_low();
        let rev = store.resources_revision();
        if self.filter_cache_valid
            && self.filter_cache_rev == rev
            && self.filter_cache_tab == self.tab
            && self.filter_cache_query == self.cached_query_low
        {
            return;
        }
        self.filtered_indices.clear();
        let query = self.cached_query_low.as_str();
        match self.tab {
            ResourceTab::Vocab => {
                if query.is_empty() {
                    self.filtered_indices.extend(0..store.bundle.vocab.len());
                } else {
                    if self.vocab_haystacks_rev != Some(rev)
                        || self.vocab_haystacks.len() != store.bundle.vocab.len()
                    {
                        self.vocab_haystacks =
                            store.bundle.vocab.iter().map(vocab_haystack).collect();
                        self.vocab_haystacks_rev = Some(rev);
                    }
                    for (idx, hay) in self.vocab_haystacks.iter().enumerate() {
                        if hay.contains(query) {
                            self.filtered_indices.push(idx);
                        }
                    }
                }
            }
            ResourceTab::Expressions => {
                if query.is_empty() {
                    self.filtered_indices
                        .extend(0..store.bundle.expressions.len());
                } else {
                    if self.expr_haystacks_rev != Some(rev)
                        || self.expr_haystacks.len() != store.bundle.expressions.len()
                    {
                        self.expr_haystacks =
                            store.bundle.expressions.iter().map(expr_haystack).collect();
                        self.expr_haystacks_rev = Some(rev);
                    }
                    for (idx, hay) in self.expr_haystacks.iter().enumerate() {
                        if hay.contains(query) {
                            self.filtered_indices.push(idx);
                        }
                    }
                }
            }
            ResourceTab::Grammar => {
                if query.is_empty() {
                    self.filtered_indices
                        .extend(0..store.bundle.grammar_points.len());
                } else {
                    if self.grammar_haystacks_rev != Some(rev)
                        || self.grammar_haystacks.len() != store.bundle.grammar_points.len()
                    {
                        self.grammar_haystacks = store
                            .bundle
                            .grammar_points
                            .iter()
                            .map(grammar_haystack)
                            .collect();
                        self.grammar_haystacks_rev = Some(rev);
                    }
                    for (idx, hay) in self.grammar_haystacks.iter().enumerate() {
                        if hay.contains(query) {
                            self.filtered_indices.push(idx);
                        }
                    }
                }
            }
            ResourceTab::GitLibrary => {}
        }
        self.filter_cache_rev = rev;
        self.filter_cache_tab = self.tab;
        self.filter_cache_query.clear();
        self.filter_cache_query.push_str(&self.cached_query_low);
        self.filter_cache_valid = true;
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
    pane_header(
        ui,
        p.domain_resources,
        Icon::Library,
        "语言资源库",
        Some("词汇、常用表达、语法点与 Git 协同资源库"),
        |ui| {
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
        },
    );
    if state.tab != prev_tab {
        state.flush_pending_row_undo(store);
        state.selected_ids.clear();
    }
    ui.add_space(6.0);

    if state.tab == ResourceTab::GitLibrary {
        return show_git_library_view(ui, store, &mut state.git_state, settings, rt);
    }

    let mut undo_pushed = false;

    inset_panel(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.add(Icon::Search.widget(14.0, p.text_muted));
            let sw = clamped_width(ui, 220.0, 120.0);
            ui.add(
                TextEdit::singleline(&mut state.search)
                    .hint_text("按 ID / 词条 / 翻译 / 标签过滤...")
                    .desired_width(sw),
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
                && danger_button(
                    ui,
                    Some(Icon::Trash),
                    &format!("批量删除 ({})", state.selected_ids.len()),
                )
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
                    if secondary_button(ui, Some(Icon::Upload), "导出 CSV").clicked() {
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
                    if secondary_button(ui, Some(Icon::Download), "导入 CSV").clicked() {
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
                    if secondary_button(ui, Some(Icon::Upload), "导出 CSV").clicked() {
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
                    if secondary_button(ui, Some(Icon::Download), "导入 CSV").clicked() {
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
                    if secondary_button(ui, Some(Icon::Upload), "导出 CSV").clicked() {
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
                    if secondary_button(ui, Some(Icon::Download), "导入 CSV").clicked() {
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

            ui.add_space(4.0);
            if secondary_button(ui, Some(Icon::Search), "查重与释义冲突").clicked() {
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

            if secondary_button(ui, Some(Icon::Package), "导出资源包").clicked() {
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
            if secondary_button(ui, Some(Icon::Download), "导入资源包").clicked() {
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
    });

    if let Some((msg, is_err)) = &state.notice {
        ui.colored_label(if *is_err { p.danger } else { p.success }, msg);
    }
    ui.add_space(4.0);

    let course_dir = store.course_dir.clone();

    match state.tab {
        ResourceTab::Vocab => {
            show_vocab_table(ui, store, state, course_dir.as_deref(), &mut undo_pushed);
        }
        ResourceTab::Expressions => {
            show_expressions_table(ui, store, state, course_dir.as_deref(), &mut undo_pushed);
        }
        ResourceTab::Grammar => {
            show_grammar_table(ui, store, state, &mut undo_pushed);
        }
        ResourceTab::GitLibrary => {}
    }

    // Grammar Point PracticeItems full 17-type editor modal (Esc closes)
    if let Some(gp_id) = state.practice_editor_grammar_id.clone() {
        let mut open = true;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        state.ensure_opts_cache(store);
        let vocab_opts = &state.cached_vocab_opts;
        let expr_opts = &state.cached_expr_opts;
        let grammar_opts = &state.cached_grammar_opts;
        let cdir = store.course_dir.clone();
        let mut media_err: Option<String> = None;
        let mut practice_changed = false;

        responsive_window(
            format!("语法点配套练习 ({gp_id})"),
            ui.ctx(),
            [760.0, 520.0],
        )
        .open(&mut open)
        .resizable(true)
        .show(ui.ctx(), |ui| {
            let p_gp = palette(ui.ctx());
            if let Some(gp) = store
                .bundle
                .grammar_points
                .iter_mut()
                .find(|g| g.id == gp_id)
            {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("语法点：{}", gp.title));
                    let cw = clamped_width(ui, 200.0, 120.0);
                    ComboBox::from_id_salt("gp_practice_add_type")
                        .selected_text(format!(
                            "{} ({})",
                            state.practice_add_type.label(),
                            state.practice_add_type.as_str()
                        ))
                        .width(cw)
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
                        practice_changed = true;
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
                                inset_panel(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        soft_badge(ui, &format!("#{} · {rt_lbl}", idx + 1), p_gp.accent_text);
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
                                    if show_interaction_item_editor(
                                        ui,
                                        item,
                                        vocab_opts,
                                        expr_opts,
                                        grammar_opts,
                                        &format!("gp_{gp_id}_{idx}"),
                                        cdir.as_deref(),
                                        &mut media_err,
                                    ) {
                                        practice_changed = true;
                                    }
                                });
                                ui.add_space(5.0);
                            }
                            if let Some((a, b)) = swap_pair {
                                list.swap(a, b);
                                practice_changed = true;
                            } else if let Some(i) = rm {
                                list.remove(i);
                                practice_changed = true;
                            }
                        } else {
                            ui.weak("暂无配套练习题，点击上方选择 17 种题型新增。");
                        }
                    });
            }
        });
        if practice_changed {
            store.mark_resources_mutated();
        }
        if let Some(err) = media_err {
            state.notice = Some((err, true));
        }
        if !open {
            state.practice_editor_grammar_id = None;
        }
    }

    // Reference-Replacement Delete Wizard Modal
    if let Some(mut wiz) = state.pending_replace_delete.take() {
        let mut open = true;
        let mut close_now = false;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        state.ensure_opts_cache(store);
        let all_opts: &[(String, String)] = match wiz.kind {
            ResourceKind::Vocab => &state.cached_vocab_opts,
            ResourceKind::Expression => &state.cached_expr_opts,
            ResourceKind::GrammarPoint => &state.cached_grammar_opts,
        };
        if wiz.replacement_id.is_empty() {
            if let Some((first_id, _)) = all_opts.iter().find(|(id, _)| id != &wiz.target_id) {
                wiz.replacement_id = first_id.clone();
            }
        }
        let picker_q = state.replace_picker_search.trim().to_lowercase();
        let filtered_opts: Vec<usize> = all_opts
            .iter()
            .enumerate()
            .filter(|(_, (id, lbl))| {
                id != &wiz.target_id
                    && (picker_q.is_empty() || lbl.to_lowercase().contains(&picker_q))
            })
            .map(|(i, _)| i)
            .collect();

        responsive_window("替换引用并删除资源", ui.ctx(), [540.0, 420.0])
            .open(&mut open)
            .resizable(true)
            .show(ui.ctx(), |ui| {
                let p_rd = palette(ui.ctx());
                ui.colored_label(
                    p_rd.warn,
                    format!(
                        "资源 `{}` 仍被 {} 处引用，无法直接删除：",
                        wiz.target_id,
                        wiz.references.len()
                    ),
                );
                ScrollArea::vertical()
                    .id_salt("ref_del_list")
                    .max_height(100.0)
                    .show(ui, |ui| {
                        for r in wiz.references.iter().take(20) {
                            ui.monospace(r);
                        }
                    });
                ui.separator();
                let cur_lbl = all_opts
                    .iter()
                    .find(|(id, _)| id == &wiz.replacement_id)
                    .map(|(_, l)| l.as_str())
                    .unwrap_or("(无可用替换项)");
                ui.horizontal_wrapped(|ui| {
                    ui.label("替换为:");
                    ui.strong(cur_lbl);
                });
                ui.add(
                    TextEdit::singleline(&mut state.replace_picker_search)
                        .hint_text("搜索替换词条 / ID...")
                        .desired_width(clamped_width(ui, 320.0, 140.0)),
                );
                ScrollArea::vertical()
                    .id_salt("replace_res_picker_scroll")
                    .max_height(130.0)
                    .show_rows(ui, 22.0, filtered_opts.len(), |ui, range| {
                        for row_i in range {
                            let opt_idx = filtered_opts[row_i];
                            let (ref id, ref lbl) = all_opts[opt_idx];
                            ui.push_id(opt_idx, |ui| {
                                let selected = wiz.replacement_id == *id;
                                if ui.selectable_label(selected, lbl).clicked() {
                                    wiz.replacement_id = id.clone();
                                }
                            });
                        }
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
        if close_now || !open {
            state.replace_picker_search.clear();
        } else {
            state.pending_replace_delete = Some(wiz);
        }
    }

    // Interactive Duplicate & Term Conflict Audit Modal
    if state.audit_modal_open {
        let mut open = true;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        enum AuditAction {
            MergeDup(usize),
            UseVocabTrans(usize),
            UseExprTrans(usize),
        }
        let mut audit_action: Option<AuditAction> = None;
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
                            for (i, d) in state.last_duplicates.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(WARN_AMBER, format!("[{}] {}", d.table, d.term));
                                    ui.monospace(&d.id);
                                    ui.weak(format!("与 {} 重复", d.duplicate_in));
                                    if let Some(keep_id) = d.duplicate_in.split(':').nth(1) {
                                        if ui
                                            .small_button(format!("合并至 {keep_id} 并删除"))
                                            .clicked()
                                        {
                                            audit_action = Some(AuditAction::MergeDup(i));
                                        }
                                    }
                                });
                            }
                            ui.add_space(8.0);
                        }
                        if !state.last_conflicts.is_empty() {
                            ui.strong("同词异译冲突:");
                            for (i, c) in state.last_conflicts.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(DANGER_RED, &c.term);
                                    ui.label(format!(
                                        "词汇({})={} vs 表达({})={}",
                                        c.vocab_id, c.vocab_translation, c.expr_id, c.expr_translation
                                    ));
                                    if ui.small_button("以词汇释义为准").clicked() {
                                        audit_action = Some(AuditAction::UseVocabTrans(i));
                                    }
                                    if ui.small_button("以表达释义为准").clicked() {
                                        audit_action = Some(AuditAction::UseExprTrans(i));
                                    }
                                });
                            }
                        }
                    });
            });
        if let Some(act) = audit_action {
            match act {
                AuditAction::MergeDup(i) => {
                    if let Some(d) = state.last_duplicates.get(i) {
                        if let Some(keep_id) = d.duplicate_in.split(':').nth(1) {
                            undo_pushed = true;
                            store.push_undo();
                            let kind = if d.table == "vocab" {
                                ResourceKind::Vocab
                            } else {
                                ResourceKind::Expression
                            };
                            rewrite_resource_id_across_bundle(&mut store.bundle, kind, &d.id, keep_id);
                            if d.table == "vocab" {
                                store.bundle.vocab.retain(|v| v.id != d.id);
                            } else {
                                store.bundle.expressions.retain(|e| e.id != d.id);
                            }
                        }
                    }
                }
                AuditAction::UseVocabTrans(i) => {
                    if let Some(c) = state.last_conflicts.get(i) {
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
                    }
                }
                AuditAction::UseExprTrans(i) => {
                    if let Some(c) = state.last_conflicts.get(i) {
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
                    }
                }
            }
            state.last_duplicates = detect_duplicates(&store.bundle);
            state.last_conflicts = detect_term_conflicts(&store.bundle);
        }
        if !open {
            state.audit_modal_open = false;
        }
    }

    if undo_pushed {
        state.pending_row_undo = None;
        state.undo_last_touch = None;
        state.filter_cache_valid = false;
    } else if let Some(last) = state.undo_last_touch {
        if !ui.ctx().wants_keyboard_input() || last.elapsed() >= Duration::from_millis(800) {
            state.flush_pending_row_undo(store);
        }
    }
    GitLibraryAction::None
}

const RESOURCE_ROW_H: f32 = 26.0;
const RESOURCE_COL_GAP: f32 = 8.0;

#[inline]
fn fixed_cell(ui: &mut Ui, width: f32, height: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_max_width(width);
            add(ui);
        },
    );
}

fn show_sticky_header(ui: &mut Ui, cols: &[(&str, f32)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = RESOURCE_COL_GAP;
        for &(title, w) in cols {
            fixed_cell(ui, w, 22.0, |ui| {
                ui.strong(title);
            });
        }
    });
    ui.separator();
}

fn show_vocab_table(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut ResourcesState,
    course_dir: Option<&std::path::Path>,
    undo_pushed: &mut bool,
) {
    state.ensure_filtered_indices(store);
    let total_rows = state.filtered_indices.len();
    let lang = store.bundle.index.language.clone();
    let mut delete_idx: Option<usize> = None;
    let has_input = has_edit_input_events(ui.ctx());
    let mut edited_row: Option<(usize, Option<VocabEntry>)> = None;
    let pending_vocab_idx = match state.pending_row_undo {
        Some(PendingResourceRowUndo::Vocab { idx, .. }) => Some(idx),
        _ => None,
    };

    const COLS: &[(&str, f32)] = &[
        ("选", 26.0),
        ("ID", 68.0),
        ("词条", 120.0),
        ("释义", 130.0),
        ("读音", 94.0),
        ("词性 (pos)", 110.0),
        ("等级", 52.0),
        ("标签 (tags)", 114.0),
        ("音频 (audioAsset)", 176.0),
        ("引入课 / 学习目标", 206.0),
        ("操作", 32.0),
    ];
    let total_w: f32 =
        COLS.iter().map(|(_, w)| *w).sum::<f32>() + RESOURCE_COL_GAP * (COLS.len() as f32);
    let stripe_col = ui.visuals().faint_bg_color;

    ScrollArea::horizontal()
        .id_salt("vocab_h_scroll")
        .show(ui, |ui| {
            ui.set_min_width(total_w);
            show_sticky_header(ui, COLS);
            if total_rows == 0 {
                ui.weak("（无匹配词汇）");
                return;
            }
            ScrollArea::vertical()
                .id_salt("vocab_table_scroll")
                .show_rows(ui, RESOURCE_ROW_H, total_rows, |ui, row_range| {
                    let start = row_range.start.min(total_rows);
                    let end = row_range.end.min(total_rows);
                    for vis_i in start..end {
                        let idx = state.filtered_indices[vis_i];
                        let Some(v) = store.bundle.vocab.get_mut(idx) else {
                            continue;
                        };
                        let need_snapshot = has_input && pending_vocab_idx != Some(idx);
                        let row_before = if need_snapshot { Some(v.clone()) } else { None };
                        let mut row_changed = false;

                        let row_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(total_w, RESOURCE_ROW_H),
                        );
                        if vis_i % 2 == 1 {
                            ui.painter().rect_filled(row_rect, 2.0, stripe_col);
                        }

                        ui.push_id(idx, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(total_w, RESOURCE_ROW_H),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = RESOURCE_COL_GAP;

                                    fixed_cell(ui, COLS[0].1, RESOURCE_ROW_H, |ui| {
                                        let mut sel = state.selected_ids.contains(&v.id);
                                        if ui.checkbox(&mut sel, "").changed() {
                                            if sel {
                                                state.selected_ids.insert(v.id.clone());
                                            } else {
                                                state.selected_ids.remove(&v.id);
                                            }
                                        }
                                    });
                                    fixed_cell(ui, COLS[1].1, RESOURCE_ROW_H, |ui| {
                                        ui.monospace(&v.id);
                                    });
                                    fixed_cell(ui, COLS[2].1, RESOURCE_ROW_H, |ui| {
                                        if ui
                                            .add(TextEdit::singleline(&mut v.term).desired_width(115.0))
                                            .changed()
                                        {
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[3].1, RESOURCE_ROW_H, |ui| {
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut v.translation)
                                                    .desired_width(125.0),
                                            )
                                            .changed()
                                        {
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[4].1, RESOURCE_ROW_H, |ui| {
                                        let mut pron = v.pronunciation.clone().unwrap_or_default();
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut pron)
                                                    .hint_text("音标/读音")
                                                    .desired_width(90.0),
                                            )
                                            .changed()
                                        {
                                            v.pronunciation = if pron.trim().is_empty() {
                                                None
                                            } else {
                                                Some(pron)
                                            };
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[5].1, RESOURCE_ROW_H, |ui| {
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
                                        ComboBox::from_id_salt(("v_pos", idx))
                                            .selected_text(pos_label)
                                            .width(105.0)
                                            .show_ui(ui, |ui| {
                                                for (k, l) in POS_CHOICES {
                                                    ui.selectable_value(
                                                        &mut cur_pos,
                                                        (*k).to_string(),
                                                        *l,
                                                    );
                                                }
                                            });
                                        if cur_pos != prev_pos {
                                            if cur_pos.is_empty() {
                                                v.extra.remove("pos");
                                            } else {
                                                v.extra.insert(
                                                    "pos".to_string(),
                                                    Value::String(cur_pos),
                                                );
                                            }
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[6].1, RESOURCE_ROW_H, |ui| {
                                        let mut lvl = v.level.clone().unwrap_or_default();
                                        if ui
                                            .add(TextEdit::singleline(&mut lvl).desired_width(48.0))
                                            .changed()
                                        {
                                            v.level = if lvl.trim().is_empty() {
                                                None
                                            } else {
                                                Some(lvl)
                                            };
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[7].1, RESOURCE_ROW_H, |ui| {
                                        let mut tags_edit = v.tags.join(", ");
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut tags_edit)
                                                    .desired_width(110.0),
                                            )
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
                                    });
                                    fixed_cell(ui, COLS[8].1, RESOURCE_ROW_H, |ui| {
                                        let mut audio = v
                                            .extra
                                            .get("audioAsset")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string();
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut audio)
                                                    .desired_width(96.0),
                                            )
                                            .changed()
                                        {
                                            if audio.trim().is_empty() {
                                                v.extra.remove("audioAsset");
                                            } else {
                                                v.extra.insert(
                                                    "audioAsset".to_string(),
                                                    Value::String(audio.clone()),
                                                );
                                            }
                                            row_changed = true;
                                        }
                                        if ui.small_button("📁").on_hover_text("选择音频").clicked()
                                        {
                                            if let Ok(Some(rel)) = pick_course_media_file(
                                                course_dir,
                                                MediaKind::Audio,
                                                Some("audio"),
                                            ) {
                                                v.extra.insert(
                                                    "audioAsset".to_string(),
                                                    Value::String(rel),
                                                );
                                                row_changed = true;
                                            }
                                        }
                                        if let Some(a) =
                                            v.extra.get("audioAsset").and_then(Value::as_str)
                                        {
                                            if !a.is_empty() {
                                                show_audio_preview_bar_for_lang(
                                                    ui, course_dir, &lang, a,
                                                );
                                            }
                                        }
                                    });
                                    fixed_cell(ui, COLS[9].1, RESOURCE_ROW_H, |ui| {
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
                                                    .desired_width(88.0),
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
                                            row_changed = true;
                                        }
                                        let mut goal = v
                                            .extra
                                            .get("learningGoal")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string();
                                        let prev_goal = goal.clone();
                                        ComboBox::from_id_salt(("vocab_goal", idx))
                                            .selected_text(match goal.as_str() {
                                                "recognition" => "认读 (recognition)",
                                                "production" => "产出 (production)",
                                                "" => "（默认）",
                                                other => other,
                                            })
                                            .width(104.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut goal,
                                                    String::new(),
                                                    "（默认）",
                                                );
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
                                                v.extra.insert(
                                                    "learningGoal".to_string(),
                                                    Value::String(goal),
                                                );
                                            }
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[10].1, RESOURCE_ROW_H, |ui| {
                                        if ui.small_button("🗑").clicked() {
                                            delete_idx = Some(idx);
                                        }
                                    });
                                },
                            );
                        });

                        if row_changed {
                            edited_row = Some((idx, row_before));
                        }
                    }
                });
        });

    if let Some((idx, before_entry)) = edited_row {
        let same_row = pending_vocab_idx == Some(idx);
        if !same_row {
            if let Some(entry) = before_entry {
                state.flush_pending_row_undo(store);
                let base_rev = store.revision();
                state.pending_row_undo = Some(PendingResourceRowUndo::Vocab {
                    idx,
                    entry,
                    base_rev,
                });
            }
        }
        store.mark_resources_mutated();
        let new_rev = store.resources_revision();
        if let Some(slot) = state.vocab_haystacks.get_mut(idx) {
            if let Some(v) = store.bundle.vocab.get(idx) {
                *slot = vocab_haystack(v);
                state.vocab_haystacks_rev = Some(new_rev);
            }
        }
        if state.cached_query_low.is_empty() {
            state.filter_cache_rev = new_rev;
        }
        state.undo_last_touch = Some(Instant::now());
    }

    if let Some(idx) = delete_idx {
        state.flush_pending_row_undo(store);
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
    state: &mut ResourcesState,
    course_dir: Option<&std::path::Path>,
    undo_pushed: &mut bool,
) {
    state.ensure_filtered_indices(store);
    let total_rows = state.filtered_indices.len();
    let lang = store.bundle.index.language.clone();
    let mut delete_idx: Option<usize> = None;
    let has_input = has_edit_input_events(ui.ctx());
    let mut edited_row: Option<(usize, Option<ExpressionEntry>)> = None;
    let pending_expr_idx = match state.pending_row_undo {
        Some(PendingResourceRowUndo::Expr { idx, .. }) => Some(idx),
        _ => None,
    };

    const COLS: &[(&str, f32)] = &[
        ("选", 26.0),
        ("ID", 68.0),
        ("表达", 164.0),
        ("释义", 164.0),
        ("读音", 94.0),
        ("等级", 52.0),
        ("标签 (tags)", 104.0),
        ("音频 (audioAsset)", 188.0),
        ("引入课 ID", 94.0),
        ("学习目标", 110.0),
        ("操作", 36.0),
    ];
    let total_w: f32 =
        COLS.iter().map(|(_, w)| *w).sum::<f32>() + RESOURCE_COL_GAP * (COLS.len() as f32);
    let stripe_col = ui.visuals().faint_bg_color;

    ScrollArea::horizontal()
        .id_salt("expr_h_scroll")
        .show(ui, |ui| {
            ui.set_min_width(total_w);
            show_sticky_header(ui, COLS);
            if total_rows == 0 {
                ui.weak("（无匹配表达）");
                return;
            }
            ScrollArea::vertical()
                .id_salt("expr_table_scroll")
                .show_rows(ui, RESOURCE_ROW_H, total_rows, |ui, row_range| {
                    let start = row_range.start.min(total_rows);
                    let end = row_range.end.min(total_rows);
                    for vis_i in start..end {
                        let idx = state.filtered_indices[vis_i];
                        let Some(e) = store.bundle.expressions.get_mut(idx) else {
                            continue;
                        };
                        let need_snapshot = has_input && pending_expr_idx != Some(idx);
                        let row_before = if need_snapshot { Some(e.clone()) } else { None };
                        let mut row_changed = false;

                        let row_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(total_w, RESOURCE_ROW_H),
                        );
                        if vis_i % 2 == 1 {
                            ui.painter().rect_filled(row_rect, 2.0, stripe_col);
                        }

                        ui.push_id(idx, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(total_w, RESOURCE_ROW_H),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = RESOURCE_COL_GAP;

                                    fixed_cell(ui, COLS[0].1, RESOURCE_ROW_H, |ui| {
                                        let mut sel = state.selected_ids.contains(&e.id);
                                        if ui.checkbox(&mut sel, "").changed() {
                                            if sel {
                                                state.selected_ids.insert(e.id.clone());
                                            } else {
                                                state.selected_ids.remove(&e.id);
                                            }
                                        }
                                    });
                                    fixed_cell(ui, COLS[1].1, RESOURCE_ROW_H, |ui| {
                                        ui.monospace(&e.id);
                                    });
                                    fixed_cell(ui, COLS[2].1, RESOURCE_ROW_H, |ui| {
                                        if ui
                                            .add(TextEdit::singleline(&mut e.term).desired_width(160.0))
                                            .changed()
                                        {
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[3].1, RESOURCE_ROW_H, |ui| {
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut e.translation)
                                                    .desired_width(160.0),
                                            )
                                            .changed()
                                        {
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[4].1, RESOURCE_ROW_H, |ui| {
                                        let mut pron = e.pronunciation.clone().unwrap_or_default();
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut pron)
                                                    .hint_text("读音")
                                                    .desired_width(90.0),
                                            )
                                            .changed()
                                        {
                                            e.pronunciation = if pron.trim().is_empty() {
                                                None
                                            } else {
                                                Some(pron)
                                            };
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[5].1, RESOURCE_ROW_H, |ui| {
                                        let mut lvl = e.level.clone().unwrap_or_default();
                                        if ui
                                            .add(TextEdit::singleline(&mut lvl).desired_width(48.0))
                                            .changed()
                                        {
                                            e.level = if lvl.trim().is_empty() {
                                                None
                                            } else {
                                                Some(lvl)
                                            };
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[6].1, RESOURCE_ROW_H, |ui| {
                                        let mut tags_edit = e.tags.join(", ");
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut tags_edit)
                                                    .desired_width(100.0),
                                            )
                                            .changed()
                                        {
                                            e.tags = tags_edit
                                                .split(',')
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(ToString::to_string)
                                                .collect();
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[7].1, RESOURCE_ROW_H, |ui| {
                                        let mut audio = e
                                            .extra
                                            .get("audioAsset")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string();
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut audio)
                                                    .desired_width(95.0),
                                            )
                                            .changed()
                                        {
                                            if audio.trim().is_empty() {
                                                e.extra.remove("audioAsset");
                                            } else {
                                                e.extra.insert(
                                                    "audioAsset".to_string(),
                                                    Value::String(audio),
                                                );
                                            }
                                            row_changed = true;
                                        }
                                        if ui.small_button("选音频").clicked() {
                                            if let Ok(Some(rel)) = pick_course_media_file(
                                                course_dir,
                                                MediaKind::Audio,
                                                Some("audio"),
                                            ) {
                                                e.extra.insert(
                                                    "audioAsset".to_string(),
                                                    Value::String(rel),
                                                );
                                                row_changed = true;
                                            }
                                        }
                                        if let Some(a) =
                                            e.extra.get("audioAsset").and_then(Value::as_str)
                                        {
                                            if !a.is_empty() {
                                                show_audio_preview_bar_for_lang(
                                                    ui, course_dir, &lang, a,
                                                );
                                            }
                                        }
                                    });
                                    fixed_cell(ui, COLS[8].1, RESOURCE_ROW_H, |ui| {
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
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[9].1, RESOURCE_ROW_H, |ui| {
                                        let mut goal = e
                                            .extra
                                            .get("learningGoal")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string();
                                        let prev_goal = goal.clone();
                                        ComboBox::from_id_salt(("expr_goal", idx))
                                            .selected_text(match goal.as_str() {
                                                "recognition" => "认读 (recognition)",
                                                "production" => "产出 (production)",
                                                _ => "（默认）",
                                            })
                                            .width(105.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut goal,
                                                    String::new(),
                                                    "（默认）",
                                                );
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
                                                e.extra.insert(
                                                    "learningGoal".to_string(),
                                                    Value::String(goal),
                                                );
                                            }
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[10].1, RESOURCE_ROW_H, |ui| {
                                        if ui.small_button("删").clicked() {
                                            delete_idx = Some(idx);
                                        }
                                    });
                                },
                            );
                        });

                        if row_changed {
                            edited_row = Some((idx, row_before));
                        }
                    }
                });
        });

    if let Some((idx, before_entry)) = edited_row {
        let same_row = pending_expr_idx == Some(idx);
        if !same_row {
            if let Some(entry) = before_entry {
                state.flush_pending_row_undo(store);
                let base_rev = store.revision();
                state.pending_row_undo = Some(PendingResourceRowUndo::Expr {
                    idx,
                    entry,
                    base_rev,
                });
            }
        }
        store.mark_resources_mutated();
        let new_rev = store.resources_revision();
        if let Some(slot) = state.expr_haystacks.get_mut(idx) {
            if let Some(e) = store.bundle.expressions.get(idx) {
                *slot = expr_haystack(e);
                state.expr_haystacks_rev = Some(new_rev);
            }
        }
        if state.cached_query_low.is_empty() {
            state.filter_cache_rev = new_rev;
        }
        state.undo_last_touch = Some(Instant::now());
    }

    if let Some(idx) = delete_idx {
        state.flush_pending_row_undo(store);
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
    state: &mut ResourcesState,
    undo_pushed: &mut bool,
) {
    state.ensure_filtered_indices(store);
    let total_rows = state.filtered_indices.len();
    let mut delete_idx: Option<usize> = None;
    let has_input = has_edit_input_events(ui.ctx());
    let mut edited_row: Option<(usize, Option<GrammarPoint>)> = None;
    let pending_grammar_idx = match state.pending_row_undo {
        Some(PendingResourceRowUndo::Grammar { idx, .. }) => Some(idx),
        _ => None,
    };

    const COLS: &[(&str, f32)] = &[
        ("选", 26.0),
        ("ID", 68.0),
        ("标题", 154.0),
        ("语法说明 (explanation)", 214.0),
        ("等级", 54.0),
        ("关联表达 ID", 114.0),
        ("例句 ID", 114.0),
        ("配套练习", 96.0),
        ("操作", 36.0),
    ];
    let total_w: f32 =
        COLS.iter().map(|(_, w)| *w).sum::<f32>() + RESOURCE_COL_GAP * (COLS.len() as f32);
    let stripe_col = ui.visuals().faint_bg_color;

    ScrollArea::horizontal()
        .id_salt("grammar_h_scroll")
        .show(ui, |ui| {
            ui.set_min_width(total_w);
            show_sticky_header(ui, COLS);
            if total_rows == 0 {
                ui.weak("（无匹配语法点）");
                return;
            }
            ScrollArea::vertical()
                .id_salt("grammar_table_scroll")
                .show_rows(ui, RESOURCE_ROW_H, total_rows, |ui, row_range| {
                    let start = row_range.start.min(total_rows);
                    let end = row_range.end.min(total_rows);
                    for vis_i in start..end {
                        let idx = state.filtered_indices[vis_i];
                        let Some(g) = store.bundle.grammar_points.get_mut(idx) else {
                            continue;
                        };
                        let need_snapshot = has_input && pending_grammar_idx != Some(idx);
                        let row_before = if need_snapshot { Some(g.clone()) } else { None };
                        let mut row_changed = false;

                        let row_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(total_w, RESOURCE_ROW_H),
                        );
                        if vis_i % 2 == 1 {
                            ui.painter().rect_filled(row_rect, 2.0, stripe_col);
                        }

                        ui.push_id(idx, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(total_w, RESOURCE_ROW_H),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = RESOURCE_COL_GAP;

                                    fixed_cell(ui, COLS[0].1, RESOURCE_ROW_H, |ui| {
                                        let mut sel = state.selected_ids.contains(&g.id);
                                        if ui.checkbox(&mut sel, "").changed() {
                                            if sel {
                                                state.selected_ids.insert(g.id.clone());
                                            } else {
                                                state.selected_ids.remove(&g.id);
                                            }
                                        }
                                    });
                                    fixed_cell(ui, COLS[1].1, RESOURCE_ROW_H, |ui| {
                                        ui.monospace(&g.id);
                                    });
                                    fixed_cell(ui, COLS[2].1, RESOURCE_ROW_H, |ui| {
                                        if ui
                                            .add(TextEdit::singleline(&mut g.title).desired_width(150.0))
                                            .changed()
                                        {
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[3].1, RESOURCE_ROW_H, |ui| {
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut g.explanation)
                                                    .desired_width(210.0),
                                            )
                                            .changed()
                                        {
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[4].1, RESOURCE_ROW_H, |ui| {
                                        let mut lvl = g.level.clone().unwrap_or_default();
                                        if ui
                                            .add(TextEdit::singleline(&mut lvl).desired_width(50.0))
                                            .changed()
                                        {
                                            g.level = if lvl.trim().is_empty() {
                                                None
                                            } else {
                                                Some(lvl)
                                            };
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[5].1, RESOURCE_ROW_H, |ui| {
                                        let mut ex_expr = g.example_expression_ids.join(", ");
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut ex_expr)
                                                    .hint_text("逗号分隔")
                                                    .desired_width(110.0),
                                            )
                                            .changed()
                                        {
                                            g.example_expression_ids = ex_expr
                                                .split(',')
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(ToString::to_string)
                                                .collect();
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[6].1, RESOURCE_ROW_H, |ui| {
                                        let mut ex_sent = g.example_sentence_ids.join(", ");
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut ex_sent)
                                                    .hint_text("逗号分隔")
                                                    .desired_width(110.0),
                                            )
                                            .changed()
                                        {
                                            g.example_sentence_ids = ex_sent
                                                .split(',')
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(ToString::to_string)
                                                .collect();
                                            row_changed = true;
                                        }
                                    });
                                    fixed_cell(ui, COLS[7].1, RESOURCE_ROW_H, |ui| {
                                        let pcount = g.practice_items.len();
                                        if ui.small_button(format!("编辑练习 ({pcount})")).clicked()
                                        {
                                            state.practice_editor_grammar_id = Some(g.id.clone());
                                        }
                                    });
                                    fixed_cell(ui, COLS[8].1, RESOURCE_ROW_H, |ui| {
                                        if ui.small_button("删").clicked() {
                                            delete_idx = Some(idx);
                                        }
                                    });
                                },
                            );
                        });

                        if row_changed {
                            edited_row = Some((idx, row_before));
                        }
                    }
                });
        });

    if let Some((idx, before_entry)) = edited_row {
        let same_row = pending_grammar_idx == Some(idx);
        if !same_row {
            if let Some(entry) = before_entry {
                state.flush_pending_row_undo(store);
                let base_rev = store.revision();
                state.pending_row_undo = Some(PendingResourceRowUndo::Grammar {
                    idx,
                    entry,
                    base_rev,
                });
            }
        }
        store.mark_resources_mutated();
        let new_rev = store.resources_revision();
        if let Some(slot) = state.grammar_haystacks.get_mut(idx) {
            if let Some(g) = store.bundle.grammar_points.get(idx) {
                *slot = grammar_haystack(g);
                state.grammar_haystacks_rev = Some(new_rev);
            }
        }
        if state.cached_query_low.is_empty() {
            state.filter_cache_rev = new_rev;
        }
        state.undo_last_touch = Some(Instant::now());
    }

    if let Some(idx) = delete_idx {
        state.flush_pending_row_undo(store);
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
