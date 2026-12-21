//! Node attribute & schema-driven lesson interaction editor + JSON tab.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use egui::{Color32, ComboBox, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use turna_course_core::{
    reject_unsafe_media_value, switch_runtime_type, switch_template, CourseBundle, CourseStore,
    FieldKind, InteractionType, Lesson, MediaKind, Section, SectionShell, TemplateType, Unit,
    LESSON_PRESETS,
};

use crate::dialogs::pick_course_media_file;
use crate::i18n::field_display_label;
use crate::icons::Icon;
use crate::theme::{interaction_category_color, palette};
use crate::ui_kit::{
    accent_card, accent_subtle_button, breadcrumb_bar, clamped_field_width, clamped_width,
    empty_state, ghost_button, icon_only_button, inset_panel, pane_header, primary_button,
    responsive_action_row, secondary_button, segmented_tabs, soft_badge, surface_card,
};
use crate::views::blueprint::{show_lesson_blueprint_tracked, DialogueStageCache};
use crate::views::SelectedNode;

const LARGE_JSON_BYTES: usize = 80 * 1024;
const LARGE_JSON_LINES: usize = 2_000;

#[derive(Debug, Default, Clone, Copy)]
struct EditorMutation {
    edited: bool,
    structure_changed: bool,
}

impl EditorMutation {
    #[inline]
    fn merge(&mut self, other: Self) {
        self.edited |= other.edited;
        self.structure_changed |= other.structure_changed;
    }

    #[inline]
    fn any(self) -> bool {
        self.edited || self.structure_changed
    }
}

/// Read-only view into cached vocab / expression / grammar option lists with optional O(1) index maps.
#[derive(Clone, Copy)]
pub(crate) struct ResourceLookup<'a> {
    pub vocab_opts: &'a [(String, String)],
    pub expr_opts: &'a [(String, String)],
    pub grammar_opts: &'a [(String, String)],
    pub vocab_idx: Option<&'a HashMap<String, usize>>,
    pub expr_idx: Option<&'a HashMap<String, usize>>,
    pub grammar_idx: Option<&'a HashMap<String, usize>>,
}

impl<'a> ResourceLookup<'a> {
    pub fn from_slices(
        vocab_opts: &'a [(String, String)],
        expr_opts: &'a [(String, String)],
        grammar_opts: &'a [(String, String)],
    ) -> Self {
        Self {
            vocab_opts,
            expr_opts,
            grammar_opts,
            vocab_idx: None,
            expr_idx: None,
            grammar_idx: None,
        }
    }

    pub fn lookup_vocab<'b>(&self, id: &'b str, empty_fallback: &'b str) -> &'b str
    where
        'a: 'b,
    {
        lookup_resource_label(self.vocab_opts, self.vocab_idx, id, empty_fallback)
    }

    pub fn lookup_expr<'b>(&self, id: &'b str, empty_fallback: &'b str) -> &'b str
    where
        'a: 'b,
    {
        lookup_resource_label(self.expr_opts, self.expr_idx, id, empty_fallback)
    }
}

pub(crate) fn lookup_resource_label<'a>(
    opts: &'a [(String, String)],
    idx_map: Option<&HashMap<String, usize>>,
    id: &'a str,
    empty_fallback: &'a str,
) -> &'a str {
    if id.is_empty() {
        return empty_fallback;
    }
    if let Some(map) = idx_map {
        if let Some(&idx) = map.get(id) {
            if let Some((_, lbl)) = opts.get(idx) {
                return lbl.as_str();
            }
        }
        return id;
    }
    opts.iter()
        .find(|(oid, _)| oid == id)
        .map(|(_, l)| l.as_str())
        .unwrap_or(id)
}

#[inline]
pub(crate) fn truncate_preview(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

#[derive(Debug, Clone)]
pub enum EditorExternalAction {
    None,
    RequestAiEdit(SelectedNode),
    OpenNewLessonWizard { section_id: String, unit_id: String },
    Toast(String, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessonTab {
    Blueprint,
    Form,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeSimpleTab {
    Form,
    Json,
}

enum EditorUndoBase {
    Section {
        sec_id: String,
        section: Section,
        shell: Option<SectionShell>,
        base_rev: u64,
        last_seen_rev: u64,
    },
    Unit {
        sec_id: String,
        unit_id: String,
        unit: Unit,
        base_rev: u64,
        last_seen_rev: u64,
    },
    Lesson {
        sec_id: String,
        unit_id: String,
        lesson_id: String,
        lesson: Lesson,
        base_rev: u64,
        last_seen_rev: u64,
    },
}

pub struct EditorState {
    pub lesson_tab: LessonTab,
    pub section_tab: NodeSimpleTab,
    pub unit_tab: NodeSimpleTab,
    pub last_opened_lesson_id: String,
    pub attr_bar_open_by_kind: HashMap<String, bool>,
    pub focus_name_requested: bool,
    pub pending_template_switch: Option<(String, TemplateType)>,
    pub add_item_type: InteractionType,
    pub new_lesson_template: TemplateType,
    pub json_draft_lesson_id: String,
    pub json_draft: String,
    pub json_error: Option<String>,
    pub node_json_key: String,
    pub node_json_draft: String,
    pub node_json_error: Option<String>,
    /// Single-node granular Undo baseline (zero per-frame CourseBundle::clone!).
    undo_base: Option<EditorUndoBase>,
    undo_dirty: bool,
    undo_last_touch: Option<Instant>,
    /// Resources-revision-cached option lists + O(1) ID-to-index lookup maps.
    cached_opts_rev: Option<u64>,
    cached_vocab_opts: Vec<(String, String)>,
    cached_expr_opts: Vec<(String, String)>,
    cached_grammar_opts: Vec<(String, String)>,
    vocab_idx_map: HashMap<String, usize>,
    expr_idx_map: HashMap<String, usize>,
    grammar_idx_map: HashMap<String, usize>,
    /// Pre-split line caches for huge Section/Unit/Lesson JSON virtualized read-only preview.
    node_json_lines: Vec<String>,
    node_json_unlocked: bool,
    json_draft_lines: Vec<String>,
    json_draft_unlocked: bool,
    /// Cached dialogue stage interaction IDs keyed by `(lesson_id, content_revision)`.
    dialogue_stage_cache: DialogueStageCache,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            lesson_tab: LessonTab::Form,
            section_tab: NodeSimpleTab::Form,
            unit_tab: NodeSimpleTab::Form,
            last_opened_lesson_id: String::new(),
            attr_bar_open_by_kind: HashMap::new(),
            focus_name_requested: false,
            pending_template_switch: None,
            add_item_type: InteractionType::MultipleChoice,
            new_lesson_template: TemplateType::Intro,
            json_draft_lesson_id: String::new(),
            json_draft: String::new(),
            json_error: None,
            node_json_key: String::new(),
            node_json_draft: String::new(),
            node_json_error: None,
            undo_base: None,
            undo_dirty: false,
            undo_last_touch: None,
            cached_opts_rev: None,
            cached_vocab_opts: Vec::new(),
            cached_expr_opts: Vec::new(),
            cached_grammar_opts: Vec::new(),
            vocab_idx_map: HashMap::new(),
            expr_idx_map: HashMap::new(),
            grammar_idx_map: HashMap::new(),
            node_json_lines: Vec::new(),
            node_json_unlocked: false,
            json_draft_lines: Vec::new(),
            json_draft_unlocked: false,
            dialogue_stage_cache: DialogueStageCache::default(),
        }
    }
}

impl EditorState {
    pub fn reset_for_course_switch(&mut self) {
        self.last_opened_lesson_id.clear();
        self.pending_template_switch = None;
        self.json_draft_lesson_id.clear();
        self.json_draft.clear();
        self.json_error = None;
        self.node_json_key.clear();
        self.node_json_draft.clear();
        self.node_json_error = None;
        self.undo_base = None;
        self.undo_dirty = false;
        self.undo_last_touch = None;
        self.cached_opts_rev = None;
        self.cached_vocab_opts.clear();
        self.cached_expr_opts.clear();
        self.cached_grammar_opts.clear();
        self.vocab_idx_map.clear();
        self.expr_idx_map.clear();
        self.grammar_idx_map.clear();
        self.node_json_lines.clear();
        self.node_json_unlocked = false;
        self.json_draft_lines.clear();
        self.json_draft_unlocked = false;
        self.dialogue_stage_cache.clear();
        self.focus_name_requested = false;
    }

    fn ensure_resource_opts(&mut self, store: &CourseStore) {
        let rev = store.resources_revision();
        if self.cached_opts_rev == Some(rev) {
            return;
        }
        self.cached_vocab_opts.clear();
        self.vocab_idx_map.clear();
        self.cached_vocab_opts.reserve(store.bundle.vocab.len());
        self.vocab_idx_map.reserve(store.bundle.vocab.len());
        for (idx, v) in store.bundle.vocab.iter().enumerate() {
            self.vocab_idx_map.insert(v.id.clone(), idx);
            self.cached_vocab_opts.push((
                v.id.clone(),
                format!("{} — {} ({})", v.term, v.translation, v.id),
            ));
        }

        self.cached_expr_opts.clear();
        self.expr_idx_map.clear();
        self.cached_expr_opts.reserve(store.bundle.expressions.len());
        self.expr_idx_map.reserve(store.bundle.expressions.len());
        for (idx, e) in store.bundle.expressions.iter().enumerate() {
            self.expr_idx_map.insert(e.id.clone(), idx);
            self.cached_expr_opts.push((
                e.id.clone(),
                format!("{} — {} ({})", e.term, e.translation, e.id),
            ));
        }

        self.cached_grammar_opts.clear();
        self.grammar_idx_map.clear();
        self.cached_grammar_opts.reserve(store.bundle.grammar_points.len());
        self.grammar_idx_map.reserve(store.bundle.grammar_points.len());
        for (idx, g) in store.bundle.grammar_points.iter().enumerate() {
            self.grammar_idx_map.insert(g.id.clone(), idx);
            self.cached_grammar_opts
                .push((g.id.clone(), format!("{} ({})", g.title, g.id)));
        }
        self.cached_opts_rev = Some(rev);
    }

    fn flush_undo_base(&mut self, store: &mut CourseStore) {
        if !self.undo_dirty {
            return;
        }
        self.undo_dirty = false;
        self.undo_last_touch = None;
        if let Some(base) = self.undo_base.take() {
            match base {
                EditorUndoBase::Section {
                    sec_id,
                    section,
                    shell,
                    base_rev,
                    ..
                } => {
                    store.push_section_undo(sec_id, section, shell, Some(base_rev));
                }
                EditorUndoBase::Unit {
                    sec_id,
                    unit_id,
                    unit,
                    base_rev,
                    ..
                } => {
                    store.push_unit_undo(sec_id, unit_id, unit, Some(base_rev));
                }
                EditorUndoBase::Lesson {
                    sec_id,
                    unit_id,
                    lesson_id,
                    lesson,
                    base_rev,
                    ..
                } => {
                    store.push_lesson_undo(sec_id, unit_id, lesson_id, lesson, Some(base_rev));
                }
            }
        }
    }

    fn sync_undo_base(&mut self, store: &mut CourseStore, selected: &SelectedNode) {
        let rev = store.revision();
        let matches_selected = match (&self.undo_base, selected) {
            (Some(EditorUndoBase::Section { sec_id, last_seen_rev, .. }), SelectedNode::Section(s)) => {
                sec_id == s && *last_seen_rev == rev
            }
            (
                Some(EditorUndoBase::Unit {
                    sec_id,
                    unit_id,
                    last_seen_rev,
                    ..
                }),
                SelectedNode::Unit {
                    section_id,
                    unit_id: u,
                },
            ) => sec_id == section_id && unit_id == u && *last_seen_rev == rev,
            (
                Some(EditorUndoBase::Lesson {
                    sec_id,
                    unit_id,
                    lesson_id,
                    last_seen_rev,
                    ..
                }),
                SelectedNode::Lesson {
                    section_id,
                    unit_id: u,
                    lesson_id: l,
                },
            ) => sec_id == section_id && unit_id == u && lesson_id == l && *last_seen_rev == rev,
            (None, SelectedNode::None) => true,
            _ => false,
        };
        if matches_selected {
            return;
        }
        // Selection changed or external store revision changed (undo/redo/AI): flush pending if selection changed
        if self.undo_dirty {
            let same_rev = match &self.undo_base {
                Some(EditorUndoBase::Section { last_seen_rev, .. })
                | Some(EditorUndoBase::Unit { last_seen_rev, .. })
                | Some(EditorUndoBase::Lesson { last_seen_rev, .. }) => *last_seen_rev == rev,
                None => false,
            };
            if same_rev {
                self.flush_undo_base(store);
            } else {
                self.undo_dirty = false;
                self.undo_last_touch = None;
                self.undo_base = None;
            }
        }
        let rev = store.revision();
        self.undo_base = match selected {
            SelectedNode::None => None,
            SelectedNode::Section(sid) => store
                .bundle
                .sections
                .iter()
                .find(|s| s.id == *sid)
                .map(|sec| {
                    let shell = store
                        .bundle
                        .index
                        .sections
                        .iter()
                        .find(|sh| sh.id == *sid)
                        .cloned();
                    EditorUndoBase::Section {
                        sec_id: sid.clone(),
                        section: sec.clone(),
                        shell,
                        base_rev: rev,
                        last_seen_rev: rev,
                    }
                }),
            SelectedNode::Unit {
                section_id,
                unit_id,
            } => store
                .bundle
                .sections
                .iter()
                .find(|s| s.id == *section_id)
                .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
                .map(|unit| EditorUndoBase::Unit {
                    sec_id: section_id.clone(),
                    unit_id: unit_id.clone(),
                    unit: unit.clone(),
                    base_rev: rev,
                    last_seen_rev: rev,
                }),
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
                .and_then(|u| u.lessons.iter().find(|l| l.id == *lesson_id))
                .map(|lesson| EditorUndoBase::Lesson {
                    sec_id: section_id.clone(),
                    unit_id: unit_id.clone(),
                    lesson_id: lesson_id.clone(),
                    lesson: lesson.clone(),
                    base_rev: rev,
                    last_seen_rev: rev,
                }),
        };
    }

    fn current_node_differs_from_base(&self, store: &CourseStore) -> bool {
        match &self.undo_base {
            None => false,
            Some(EditorUndoBase::Section { sec_id, section, .. }) => store
                .bundle
                .sections
                .iter()
                .find(|s| s.id == *sec_id)
                .is_some_and(|cur| cur != section),
            Some(EditorUndoBase::Unit {
                sec_id,
                unit_id,
                unit,
                ..
            }) => store
                .bundle
                .sections
                .iter()
                .find(|s| s.id == *sec_id)
                .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
                .is_some_and(|cur| cur != unit),
            Some(EditorUndoBase::Lesson {
                sec_id,
                unit_id,
                lesson_id,
                lesson,
                ..
            }) => store
                .bundle
                .sections
                .iter()
                .find(|s| s.id == *sec_id)
                .and_then(|s| s.units.iter().find(|u| u.id == *unit_id))
                .and_then(|u| u.lessons.iter().find(|l| l.id == *lesson_id))
                .is_some_and(|cur| cur != lesson),
        }
    }

    fn set_last_seen_rev(&mut self, rev: u64) {
        match &mut self.undo_base {
            Some(EditorUndoBase::Section { last_seen_rev, .. })
            | Some(EditorUndoBase::Unit { last_seen_rev, .. })
            | Some(EditorUndoBase::Lesson { last_seen_rev, .. }) => *last_seen_rev = rev,
            None => {}
        }
    }
}

pub fn show_editor_panel(
    ui: &mut Ui,
    store: &mut CourseStore,
    selected: &mut SelectedNode,
    state: &mut EditorState,
) -> EditorExternalAction {
    state.sync_undo_base(store, selected);
    let mut undo_already_pushed = false;
    let mut mutation = EditorMutation::default();
    let action = match selected.clone() {
        SelectedNode::None => {
            empty_state(
                ui,
                Icon::FolderOpen,
                "选择课程节点开始编辑",
                "在左侧课程树点击任意 Section / Unit / Lesson，或使用 Ctrl+K 快速跳转",
            );
            EditorExternalAction::None
        }
        SelectedNode::Section(sec_id) => show_section_editor(
            ui,
            store,
            &sec_id,
            selected,
            state,
            &mut undo_already_pushed,
            &mut mutation,
        ),
        SelectedNode::Unit {
            section_id,
            unit_id,
        } => show_unit_editor(
            ui,
            store,
            &section_id,
            &unit_id,
            selected,
            state,
            &mut undo_already_pushed,
            &mut mutation,
        ),
        SelectedNode::Lesson {
            section_id,
            unit_id,
            lesson_id,
        } => show_lesson_editor(
            ui,
            store,
            &section_id,
            &unit_id,
            &lesson_id,
            selected,
            state,
            &mut undo_already_pushed,
            &mut mutation,
        ),
    };
    let typing = ui.ctx().wants_keyboard_input();
    if undo_already_pushed {
        state.undo_base = None;
        state.undo_dirty = false;
        state.undo_last_touch = None;
    } else if mutation.any() {
        // Explicit mutation tracking: zero pointer-move PartialEq and granular content vs structure invalidation!
        if mutation.structure_changed {
            store.mark_structure_mutated();
        } else {
            store.mark_content_mutated();
        }
        state.set_last_seen_rev(store.revision());
        state.undo_dirty = true;
        if typing {
            state.undo_last_touch = Some(Instant::now());
            ui.ctx().request_repaint_after(Duration::from_millis(850));
        } else {
            state.flush_undo_base(store);
        }
    } else if state.undo_dirty {
        let debounced_out = !typing
            || state
                .undo_last_touch
                .is_some_and(|t| t.elapsed() > Duration::from_millis(800));
        if debounced_out {
            if state.current_node_differs_from_base(store) {
                state.flush_undo_base(store);
            } else {
                state.undo_dirty = false;
                state.undo_last_touch = None;
            }
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(850));
        }
    }
    action
}

fn show_section_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    selected: &mut SelectedNode,
    state: &mut EditorState,
    undo_already_pushed: &mut bool,
    mutation: &mut EditorMutation,
) -> EditorExternalAction {
    let mut ext_action = EditorExternalAction::None;
    let Some(idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return ext_action;
    };

    let sec_options: Vec<(String, String)> = store
        .bundle
        .sections
        .iter()
        .filter(|s| s.id != sec_id)
        .map(|s| (s.id.clone(), format!("{} ({})", s.name, s.id)))
        .collect();

    let p = palette(ui.ctx());
    let sec_title = format!("Section · {}", store.bundle.sections[idx].name);
    pane_header(
        ui,
        p.domain_editor,
        Icon::Folder,
        &sec_title,
        Some(sec_id),
        |ui| {
            segmented_tabs(
                ui,
                &mut state.section_tab,
                &[
                    (NodeSimpleTab::Form, Some(Icon::Pencil), "属性"),
                    (NodeSimpleTab::Json, Some(Icon::Code), "JSON"),
                ],
            );
            ui.add_space(4.0);
            if accent_subtle_button(ui, Some(Icon::Sparkles), "AI 编辑此章节", p.domain_workshop)
                .clicked()
            {
                ext_action = EditorExternalAction::RequestAiEdit(SelectedNode::Section(
                    sec_id.to_string(),
                ));
            }
        },
    );
    ui.add_space(8.0);

    if state.section_tab == NodeSimpleTab::Json {
        let key = format!("sec:{sec_id}");
        if state.node_json_key != key {
            state.node_json_draft =
                serde_json::to_string_pretty(&store.bundle.sections[idx]).unwrap_or_default();
            populate_json_lines(&state.node_json_draft, &mut state.node_json_lines);
            state.node_json_unlocked = false;
            state.node_json_key = key;
            state.node_json_error = None;
        }
        let format_shortcut = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)
        });
        ui.horizontal_wrapped(|ui| {
            if primary_button(ui, Some(Icon::Check), "应用 JSON 修改").clicked() {
                match serde_json::from_str::<Section>(&state.node_json_draft) {
                    Ok(mut parsed) => {
                        parsed.id = sec_id.to_string();
                        *undo_already_pushed = true;
                        let before_sec = store.bundle.sections[idx].clone();
                        let before_shell = store
                            .bundle
                            .index
                            .sections
                            .iter()
                            .find(|s| s.id == sec_id)
                            .cloned();
                        store.push_section_undo(
                            sec_id.to_string(),
                            before_sec,
                            before_shell,
                            None,
                        );
                        store.bundle.sections[idx] = parsed;
                        turna_course_core::project_section_shells(
                            &mut store.bundle.index,
                            &store.bundle.sections,
                        );
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "JSON 解析失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if secondary_button(ui, Some(Icon::Code), "格式化 JSON (Ctrl+Shift+F)").clicked()
                || format_shortcut
            {
                match serde_json::from_str::<Value>(&state.node_json_draft) {
                    Ok(v) => {
                        state.node_json_draft = serde_json::to_string_pretty(&v).unwrap_or_default();
                        populate_json_lines(&state.node_json_draft, &mut state.node_json_lines);
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "格式化失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if ghost_button(ui, Some(Icon::RefreshCw), "重新从模型同步").clicked() {
                state.node_json_draft =
                    serde_json::to_string_pretty(&store.bundle.sections[idx]).unwrap_or_default();
                populate_json_lines(&state.node_json_draft, &mut state.node_json_lines);
                state.node_json_unlocked = false;
                state.node_json_error = None;
            }
        });
        if let Some(err) = &state.node_json_error {
            ui.colored_label(p.danger, err);
        }
        show_json_code_area(
            ui,
            "sec_json_scroll",
            &mut state.node_json_draft,
            &mut state.node_json_lines,
            &mut state.node_json_unlocked,
        );
        return ext_action;
    }

    let mut clear_shell_level = false;
    {
        let sec = &mut store.bundle.sections[idx];
        surface_card(ui, |ui| {
            let field_w = clamped_field_width(ui, 420.0, 140.0);
            egui::Grid::new("sec_props_grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("ID (不可变):");
                    ui.monospace(&sec.id);
                    ui.end_row();

                    ui.label("名称:");
                    let name_resp =
                        ui.add(TextEdit::singleline(&mut sec.name).desired_width(field_w));
                    if state.focus_name_requested {
                        name_resp.request_focus();
                        state.focus_name_requested = false;
                    }
                    if name_resp.changed() {
                        mutation.edited = true;
                        mutation.structure_changed = true;
                    }
                    ui.end_row();

                    ui.label("CEFR 等级:");
                    let cur_lv = sec.level.as_deref().unwrap_or("");
                    let mut next_lv: Option<Option<&'static str>> = None;
                    ComboBox::from_id_salt("sec_cefr_level_combo")
                        .selected_text(if cur_lv.is_empty() { "（未设置）" } else { cur_lv })
                        .width(clamped_width(ui, 140.0, 100.0))
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(cur_lv.is_empty(), "（未设置）").clicked() {
                                next_lv = Some(None);
                            }
                            for lv in ["A1", "A2", "B1", "B2", "C1", "C2"] {
                                if ui.selectable_label(cur_lv == lv, lv).clicked() {
                                    next_lv = Some(Some(lv));
                                }
                            }
                        });
                    if let Some(new_lv) = next_lv {
                        sec.level = new_lv.map(str::to_string);
                        clear_shell_level = new_lv.is_none();
                        mutation.edited = true;
                        mutation.structure_changed = true;
                    }
                    ui.end_row();

                    ui.label("描述:");
                    if ui
                        .add(
                            TextEdit::multiline(&mut sec.description)
                                .desired_rows(3)
                                .desired_width(field_w),
                        )
                        .changed()
                    {
                        mutation.edited = true;
                    }
                    ui.end_row();

                    ui.label("先修章节:");
                    ui.vertical(|ui| {
                        if let Some(ref mut prereqs) = sec.prerequisite_section_ids {
                            if render_id_checklist(ui, prereqs, &sec_options, "sec_prereq") {
                                mutation.edited = true;
                            }
                        } else {
                            let mut tmp = Vec::new();
                            if render_id_checklist(ui, &mut tmp, &sec_options, "sec_prereq") {
                                sec.prerequisite_section_ids = Some(tmp);
                                mutation.edited = true;
                            }
                        }
                    });
                    ui.end_row();
                });
        });
    }

    if clear_shell_level {
        if let Some(shell) = store
            .bundle
            .index
            .sections
            .iter_mut()
            .find(|s| s.id == sec_id)
        {
            shell.level = None;
        }
    }

    ui.add_space(12.0);
    if ui.button("➕ 新增 Unit").clicked() {
        *undo_already_pushed = true;
        if let Some(uid) = store.add_unit(sec_id, "新单元") {
            *selected = SelectedNode::Unit {
                section_id: sec_id.to_string(),
                unit_id: uid,
            };
        }
    }
    ext_action
}

#[allow(clippy::too_many_arguments)]
fn show_unit_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    unit_id: &str,
    selected: &mut SelectedNode,
    state: &mut EditorState,
    undo_already_pushed: &mut bool,
    mutation: &mut EditorMutation,
) -> EditorExternalAction {
    let mut ext_action = EditorExternalAction::None;
    let Some(s_idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return ext_action;
    };
    let Some(u_idx) = store.bundle.sections[s_idx]
        .units
        .iter()
        .position(|u| u.id == unit_id)
    else {
        ui.label("未找到该 Unit");
        return ext_action;
    };

    // Restrict prerequisiteUnitIds to sibling units within the SAME Section
    let unit_options: Vec<(String, String)> = store.bundle.sections[s_idx]
        .units
        .iter()
        .filter(|u| u.id != unit_id)
        .map(|u| (u.id.clone(), format!("{} ({})", u.name, u.id)))
        .collect();

    let p = palette(ui.ctx());
    let sec_name = store.bundle.sections[s_idx].name.clone();
    let unit_name = store.bundle.sections[s_idx].units[u_idx].name.clone();
    if let Some(0) = breadcrumb_bar(
        ui,
        &[
            (&sec_name, Some(p.domain_tree)),
            (&unit_name, Some(p.domain_editor)),
        ],
    ) {
        *selected = SelectedNode::Section(sec_id.to_string());
        return ext_action;
    }
    ui.add_space(4.0);
    pane_header(
        ui,
        p.domain_editor,
        Icon::BookOpen,
        &format!("Unit · {unit_name}"),
        Some(unit_id),
        |ui| {
            segmented_tabs(
                ui,
                &mut state.unit_tab,
                &[
                    (NodeSimpleTab::Form, Some(Icon::Pencil), "属性"),
                    (NodeSimpleTab::Json, Some(Icon::Code), "JSON"),
                ],
            );
            ui.add_space(4.0);
            if accent_subtle_button(ui, Some(Icon::Sparkles), "AI 编辑此单元", p.domain_workshop)
                .clicked()
            {
                ext_action = EditorExternalAction::RequestAiEdit(SelectedNode::Unit {
                    section_id: sec_id.to_string(),
                    unit_id: unit_id.to_string(),
                });
            }
        },
    );
    ui.add_space(8.0);

    if state.unit_tab == NodeSimpleTab::Json {
        let key = format!("unit:{sec_id}:{unit_id}");
        if state.node_json_key != key {
            state.node_json_draft =
                serde_json::to_string_pretty(&store.bundle.sections[s_idx].units[u_idx])
                    .unwrap_or_default();
            populate_json_lines(&state.node_json_draft, &mut state.node_json_lines);
            state.node_json_unlocked = false;
            state.node_json_key = key;
            state.node_json_error = None;
        }
        let format_shortcut = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)
        });
        ui.horizontal_wrapped(|ui| {
            if primary_button(ui, Some(Icon::Check), "应用 JSON 修改").clicked() {
                match serde_json::from_str::<Unit>(&state.node_json_draft) {
                    Ok(mut parsed) => {
                        parsed.id = unit_id.to_string();
                        *undo_already_pushed = true;
                        let before_unit = store.bundle.sections[s_idx].units[u_idx].clone();
                        store.push_unit_undo(
                            sec_id.to_string(),
                            unit_id.to_string(),
                            before_unit,
                            None,
                        );
                        store.bundle.sections[s_idx].units[u_idx] = parsed;
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "JSON 解析失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if secondary_button(ui, Some(Icon::Code), "格式化 JSON (Ctrl+Shift+F)").clicked()
                || format_shortcut
            {
                match serde_json::from_str::<Value>(&state.node_json_draft) {
                    Ok(v) => {
                        state.node_json_draft = serde_json::to_string_pretty(&v).unwrap_or_default();
                        populate_json_lines(&state.node_json_draft, &mut state.node_json_lines);
                        state.node_json_error = None;
                    }
                    Err(e) => {
                        state.node_json_error = Some(format!(
                            "格式化失败（第 {} 行第 {} 列）: {e}",
                            e.line(),
                            e.column()
                        ));
                    }
                }
            }
            if ghost_button(ui, Some(Icon::RefreshCw), "重新从模型同步").clicked() {
                state.node_json_draft =
                    serde_json::to_string_pretty(&store.bundle.sections[s_idx].units[u_idx])
                        .unwrap_or_default();
                populate_json_lines(&state.node_json_draft, &mut state.node_json_lines);
                state.node_json_unlocked = false;
                state.node_json_error = None;
            }
        });
        if let Some(err) = &state.node_json_error {
            ui.colored_label(p.danger, err);
        }
        show_json_code_area(
            ui,
            "unit_json_scroll",
            &mut state.node_json_draft,
            &mut state.node_json_lines,
            &mut state.node_json_unlocked,
        );
        return ext_action;
    }

    {
        let u = &mut store.bundle.sections[s_idx].units[u_idx];
        surface_card(ui, |ui| {
            let field_w = clamped_field_width(ui, 420.0, 140.0);
            egui::Grid::new("unit_props_grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("ID (不可变):");
                    ui.monospace(&u.id);
                    ui.end_row();

                    ui.label("名称:");
                    let name_resp =
                        ui.add(TextEdit::singleline(&mut u.name).desired_width(field_w));
                    if state.focus_name_requested {
                        name_resp.request_focus();
                        state.focus_name_requested = false;
                    }
                    if name_resp.changed() {
                        mutation.edited = true;
                        mutation.structure_changed = true;
                    }
                    ui.end_row();

                    ui.label("描述:");
                    if ui
                        .add(
                            TextEdit::multiline(&mut u.description)
                                .desired_rows(3)
                                .desired_width(field_w),
                        )
                        .changed()
                    {
                        mutation.edited = true;
                    }
                    ui.end_row();

                    ui.label("先修单元:");
                    ui.vertical(|ui| {
                        let prereq_changed = if let Some(ref mut prereqs) = u.prerequisite_unit_ids
                        {
                            let ch = render_id_checklist(ui, prereqs, &unit_options, "unit_prereq");
                            if ch && prereqs.is_empty() {
                                u.prerequisite_unit_ids = None;
                            }
                            ch
                        } else {
                            let mut tmp = Vec::new();
                            let ch = render_id_checklist(ui, &mut tmp, &unit_options, "unit_prereq");
                            if ch && !tmp.is_empty() {
                                u.prerequisite_unit_ids = Some(tmp);
                            }
                            ch
                        };
                        if prereq_changed {
                            u.extra.remove("prerequisiteUnitIds");
                            mutation.edited = true;
                        }
                    });
                    ui.end_row();
                });
        });
    }

    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_id_salt("new_lesson_tpl")
            .selected_text(format!(
                "{} ({})",
                state.new_lesson_template.label(),
                state.new_lesson_template.as_str()
            ))
            .width(clamped_width(ui, 180.0, 120.0))
            .show_ui(ui, |ui| {
                for tpl in TemplateType::ALL {
                    ui.selectable_value(
                        &mut state.new_lesson_template,
                        *tpl,
                        format!("{} ({})", tpl.label(), tpl.as_str()),
                    );
                }
            });
        if primary_button(ui, Some(Icon::Plus), "快速新增课时").clicked() {
            *undo_already_pushed = true;
            let tpl = state.new_lesson_template;
            if let Some(lid) =
                store.add_lesson(sec_id, unit_id, format!("新{}", tpl.label()), tpl)
            {
                *selected = SelectedNode::Lesson {
                    section_id: sec_id.to_string(),
                    unit_id: unit_id.to_string(),
                    lesson_id: lid,
                };
            }
        }
        if secondary_button(ui, Some(Icon::Sparkles), "功能课三步向导").clicked() {
            ext_action = EditorExternalAction::OpenNewLessonWizard {
                section_id: sec_id.to_string(),
                unit_id: unit_id.to_string(),
            };
        }
    });
    ext_action
}

#[allow(clippy::too_many_arguments)]
fn show_lesson_editor(
    ui: &mut Ui,
    store: &mut CourseStore,
    sec_id: &str,
    unit_id: &str,
    lesson_id: &str,
    selected: &mut SelectedNode,
    state: &mut EditorState,
    undo_already_pushed: &mut bool,
    mutation: &mut EditorMutation,
) -> EditorExternalAction {
    let mut ext_action = EditorExternalAction::None;
    let Some(s_idx) = store.bundle.sections.iter().position(|s| s.id == sec_id) else {
        ui.label("未找到该 Section");
        return ext_action;
    };
    let Some(u_idx) = store.bundle.sections[s_idx]
        .units
        .iter()
        .position(|u| u.id == unit_id)
    else {
        ui.label("未找到该 Unit");
        return ext_action;
    };
    let Some(l_idx) = store.bundle.sections[s_idx].units[u_idx]
        .lessons
        .iter()
        .position(|l| l.id == lesson_id)
    else {
        ui.label("未找到该 Lesson");
        return ext_action;
    };

    let course_dir = store.course_dir.clone();
    let content_rev = store.content_revision();

    // Keyed by `store.resources_revision()` — typing in lesson fields NEVER rebuilds these caches!
    state.ensure_resource_opts(store);
    // Restrict prerequisiteLessonIds to sibling lessons within the SAME Unit
    let lesson_prereq_opts: Vec<(String, String)> = store.bundle.sections[s_idx].units[u_idx]
        .lessons
        .iter()
        .filter(|l| l.id != lesson_id)
        .map(|l| (l.id.clone(), format!("{} ({})", l.name, l.id)))
        .collect();

    let p = palette(ui.ctx());
    let sec_name = store.bundle.sections[s_idx].name.clone();
    let unit_name = store.bundle.sections[s_idx].units[u_idx].name.clone();
    let lesson_name = store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].name.clone();
    let tpl = store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].template_type();
    let [r, g, b] = tpl.badge_rgb();
    let tpl_color = Color32::from_rgb(r, g, b);

    // Auto-select Blueprint tab when opening a functional template lesson (`prefers_blueprint` includes Mastery)
    if state.last_opened_lesson_id != lesson_id {
        state.last_opened_lesson_id = lesson_id.to_string();
        if tpl.prefers_blueprint() {
            state.lesson_tab = LessonTab::Blueprint;
        }
    }

    if let Some(clicked_idx) = breadcrumb_bar(
        ui,
        &[
            (&sec_name, Some(p.domain_tree)),
            (&unit_name, Some(p.domain_editor)),
            (&lesson_name, Some(tpl_color)),
        ],
    ) {
        if clicked_idx == 0 {
            *selected = SelectedNode::Section(sec_id.to_string());
        } else if clicked_idx == 1 {
            *selected = SelectedNode::Unit {
                section_id: sec_id.to_string(),
                unit_id: unit_id.to_string(),
            };
        }
        return ext_action;
    }
    ui.add_space(4.0);

    let sub_meta = format!("{} · {}", tpl.label(), lesson_id);
    pane_header(
        ui,
        tpl_color,
        Icon::FileText,
        &lesson_name,
        Some(&sub_meta),
        |ui| {
            segmented_tabs(
                ui,
                &mut state.lesson_tab,
                &[
                    (LessonTab::Blueprint, Some(Icon::Layers), "蓝图"),
                    (LessonTab::Form, Some(Icon::Pencil), "高级编辑"),
                    (LessonTab::Json, Some(Icon::Code), "JSON"),
                ],
            );
            ui.add_space(4.0);
            if accent_subtle_button(ui, Some(Icon::Sparkles), "AI 编辑", p.domain_workshop)
                .clicked()
            {
                ext_action = EditorExternalAction::RequestAiEdit(SelectedNode::Lesson {
                    section_id: sec_id.to_string(),
                    unit_id: unit_id.to_string(),
                    lesson_id: lesson_id.to_string(),
                });
            }
            egui::ComboBox::from_id_salt("apply_lesson_preset_combo")
                .selected_text("套用预设...")
                .width(116.0)
                .show_ui(ui, |ui| {
                    for preset in LESSON_PRESETS {
                        if ui
                            .selectable_label(false, format!("{} — {}", preset.label, preset.description))
                            .clicked()
                        {
                            *undo_already_pushed = true;
                            store.apply_preset_to_lesson(sec_id, unit_id, lesson_id, preset.id);
                            state.json_draft_lesson_id.clear();
                        }
                    }
                });
        },
    );
    ui.add_space(8.0);

    // Template switch confirmation bar (calls `switch_template()` to migrate content safely)
    if let Some((ref target_lid, new_tpl)) = state.pending_template_switch.clone() {
        if target_lid == lesson_id {
            accent_card(ui, p.warn, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        p.warn,
                        format!(
                            "确认将本课时模板切换为「{} ({})」？将自动迁移兼容题项并保留关联语法点（支持 Undo）。",
                            new_tpl.label(),
                            new_tpl.as_str()
                        ),
                    );
                    if primary_button(ui, Some(Icon::Check), "确认切换").clicked() {
                        *undo_already_pushed = true;
                        let before_lesson =
                            store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].clone();
                        store.push_lesson_undo(
                            sec_id.to_string(),
                            unit_id.to_string(),
                            lesson_id.to_string(),
                            before_lesson,
                            None,
                        );
                        let lesson =
                            &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                        switch_template(lesson, new_tpl);
                        store.mark_structure_mutated();
                        state.json_draft_lesson_id.clear();
                        if matches!(
                            new_tpl,
                            TemplateType::Listening
                                | TemplateType::Reading
                                | TemplateType::Dialogue
                                | TemplateType::Guide
                        ) {
                            state.lesson_tab = LessonTab::Blueprint;
                        }
                        state.pending_template_switch = None;
                    }
                    if secondary_button(ui, None, "取消").clicked() {
                        state.pending_template_switch = None;
                    }
                });
            });
            ui.add_space(6.0);
        }
    }

    match state.lesson_tab {
        LessonTab::Blueprint => {
            let lesson = &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
            let prev_count = lesson.item_count();
            let prev_empty = lesson.is_empty_with_item_count(prev_count);
            let res = ResourceLookup {
                vocab_opts: &state.cached_vocab_opts,
                expr_opts: &state.cached_expr_opts,
                grammar_opts: &state.cached_grammar_opts,
                vocab_idx: Some(&state.vocab_idx_map),
                expr_idx: Some(&state.expr_idx_map),
                grammar_idx: Some(&state.grammar_idx_map),
            };
            let attr_mut = show_lesson_attributes_bar(
                ui,
                lesson,
                &lesson_prereq_opts,
                res.grammar_opts,
                &mut state.attr_bar_open_by_kind,
                &mut state.focus_name_requested,
                &mut state.pending_template_switch,
            );
            mutation.merge(attr_mut);
            ui.add_space(4.0);
            if lesson.template_type() == TemplateType::Review
                || lesson.content.contains_key("reviewPolicy")
            {
                if show_review_policy_editor_tracked(ui, lesson) {
                    mutation.edited = true;
                }
                ui.add_space(4.0);
            }
            let bp_out = show_lesson_blueprint_tracked(
                ui,
                lesson,
                course_dir.as_deref(),
                &mut state.add_item_type,
                &res,
                Some((&mut state.dialogue_stage_cache, content_rev)),
            );
            if bp_out.edited {
                mutation.edited = true;
            }
            if bp_out.structure_changed {
                mutation.structure_changed = true;
            }
            if mutation.edited && !mutation.structure_changed {
                let cur_count = lesson.item_count();
                let cur_empty = lesson.is_empty_with_item_count(cur_count);
                if cur_count != prev_count || cur_empty != prev_empty {
                    mutation.structure_changed = true;
                }
            }
            if mutation.any() {
                state.json_draft_lesson_id.clear();
            }
            if let Some(err) = bp_out.media_err {
                ext_action = EditorExternalAction::Toast(err, true);
            }
        }
        LessonTab::Form => {
            let mut media_err: Option<String> = None;
            let lesson = &mut store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
            let prev_count = lesson.item_count();
            let prev_empty = lesson.is_empty_with_item_count(prev_count);
            let res = ResourceLookup {
                vocab_opts: &state.cached_vocab_opts,
                expr_opts: &state.cached_expr_opts,
                grammar_opts: &state.cached_grammar_opts,
                vocab_idx: Some(&state.vocab_idx_map),
                expr_idx: Some(&state.expr_idx_map),
                grammar_idx: Some(&state.grammar_idx_map),
            };
            ScrollArea::vertical()
                .id_salt("lesson_form_scroll")
                .show(ui, |ui| {
                    let attr_mut = show_lesson_attributes_bar(
                        ui,
                        lesson,
                        &lesson_prereq_opts,
                        res.grammar_opts,
                        &mut state.attr_bar_open_by_kind,
                        &mut state.focus_name_requested,
                        &mut state.pending_template_switch,
                    );
                    mutation.merge(attr_mut);
                    ui.add_space(6.0);
                    if lesson.template_type() == TemplateType::Review
                        || lesson.content.contains_key("reviewPolicy")
                    {
                        if show_review_policy_editor_tracked(ui, lesson) {
                            mutation.edited = true;
                        }
                        ui.add_space(6.0);
                    }
                    let form_mut = show_lesson_content_form(
                        ui,
                        lesson,
                        &res,
                        &mut state.add_item_type,
                        course_dir.as_deref(),
                        &mut media_err,
                    );
                    mutation.merge(form_mut);
                });
            if mutation.edited && !mutation.structure_changed {
                let cur_count = lesson.item_count();
                let cur_empty = lesson.is_empty_with_item_count(cur_count);
                if cur_count != prev_count || cur_empty != prev_empty {
                    mutation.structure_changed = true;
                }
            }
            if mutation.any() {
                state.json_draft_lesson_id.clear();
            }
            if let Some(err) = media_err {
                ext_action = EditorExternalAction::Toast(err, true);
            }
        }
        LessonTab::Json => {
            if state.json_draft_lesson_id != lesson_id {
                let lesson = &store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                state.json_draft = serde_json::to_string_pretty(lesson).unwrap_or_default();
                populate_json_lines(&state.json_draft, &mut state.json_draft_lines);
                state.json_draft_unlocked = false;
                state.json_draft_lesson_id = lesson_id.to_string();
                state.json_error = None;
            }
            let format_shortcut = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)
            });
            ui.horizontal_wrapped(|ui| {
                if primary_button(ui, Some(Icon::Check), "应用 JSON 修改").clicked() {
                    match serde_json::from_str::<Lesson>(&state.json_draft) {
                        Ok(mut parsed) => {
                            // Enforce immutable ID constraint!
                            parsed.id = lesson_id.to_string();
                            *undo_already_pushed = true;
                            let before_lesson =
                                store.bundle.sections[s_idx].units[u_idx].lessons[l_idx].clone();
                            store.push_lesson_undo(
                                sec_id.to_string(),
                                unit_id.to_string(),
                                lesson_id.to_string(),
                                before_lesson,
                                None,
                            );
                            store.bundle.sections[s_idx].units[u_idx].lessons[l_idx] = parsed;
                            store.mark_structure_mutated();
                            state.json_error = None;
                        }
                        Err(e) => {
                            state.json_error = Some(format!(
                                "JSON 解析失败（第 {} 行第 {} 列）: {e}",
                                e.line(),
                                e.column()
                            ));
                        }
                    }
                }
                if secondary_button(ui, Some(Icon::Code), "格式化 JSON (Ctrl+Shift+F)").clicked()
                    || format_shortcut
                {
                    match serde_json::from_str::<Value>(&state.json_draft) {
                        Ok(v) => {
                            state.json_draft = serde_json::to_string_pretty(&v).unwrap_or_default();
                            populate_json_lines(&state.json_draft, &mut state.json_draft_lines);
                            state.json_error = None;
                        }
                        Err(e) => {
                            state.json_error = Some(format!(
                                "格式化失败（第 {} 行第 {} 列）: {e}",
                                e.line(),
                                e.column()
                            ));
                        }
                    }
                }
                if ghost_button(ui, Some(Icon::RefreshCw), "重新从模型同步").clicked() {
                    let lesson = &store.bundle.sections[s_idx].units[u_idx].lessons[l_idx];
                    state.json_draft = serde_json::to_string_pretty(lesson).unwrap_or_default();
                    populate_json_lines(&state.json_draft, &mut state.json_draft_lines);
                    state.json_draft_unlocked = false;
                    state.json_error = None;
                }
            });
            if let Some(err) = &state.json_error {
                ui.colored_label(p.danger, err);
            }
            show_json_code_area(
                ui,
                "lesson_json_scroll",
                &mut state.json_draft,
                &mut state.json_draft_lines,
                &mut state.json_draft_unlocked,
            );
        }
    }
    ext_action
}

fn render_id_checklist(
    ui: &mut Ui,
    selected_ids: &mut Vec<String>,
    options: &[(String, String)],
    salt: &str,
) -> bool {
    let mut changed = false;
    // Show currently selected chips with quick remove
    if !selected_ids.is_empty() {
        let mut rm = None;
        ui.horizontal_wrapped(|ui| {
            for (idx, id) in selected_ids.iter().enumerate() {
                if ui.small_button(format!("{id} ×")).clicked() {
                    rm = Some(idx);
                }
            }
        });
        if let Some(i) = rm {
            selected_ids.remove(i);
            changed = true;
        }
    }
    let cw = clamped_width(ui, 320.0, 140.0);
    let popup_id = ui.make_persistent_id(salt);
    let search_id = popup_id.with("chk_q");
    let btn_resp = ui.add_sized(
        egui::vec2(cw, ui.spacing().interact_size.y),
        egui::Button::new(format!("已选 {} 项（点击勾选） ▾", selected_ids.len())).truncate(),
    );
    if btn_resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let popup_w = cw.clamp(260.0, 420.0);
    egui::popup_below_widget(
        ui,
        popup_id,
        &btn_resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(popup_w);
            ui.set_max_width(420.0);
            let show_search = options.len() > 12;
            let mut query = if show_search {
                ui.ctx()
                    .data_mut(|d| d.get_temp::<String>(search_id).unwrap_or_default())
            } else {
                String::new()
            };
            if show_search {
                ui.horizontal(|ui| {
                    let te = ui.add(
                        TextEdit::singleline(&mut query)
                            .hint_text("搜索名称 / ID...")
                            .desired_width((popup_w - 28.0).max(140.0)),
                    );
                    if btn_resp.clicked() {
                        te.request_focus();
                    }
                    if !query.is_empty() && ui.small_button("×").clicked() {
                        query.clear();
                    }
                });
                ui.ctx().data_mut(|d| d.insert_temp(search_id, query.clone()));
                ui.add_space(2.0);
            }
            let q_trimmed = query.trim().to_lowercase();
            let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
            if q_trimmed.is_empty() {
                let total = options.len();
                ScrollArea::vertical()
                    .id_salt(popup_id.with("scroll"))
                    .max_height(200.0)
                    .show_rows(ui, row_h, total.max(1), |ui, row_range| {
                        if total == 0 {
                            ui.weak("（无可选项）");
                            return;
                        }
                        for row_idx in row_range {
                            if let Some((id, label)) = options.get(row_idx) {
                                ui.push_id(row_idx, |ui| {
                                    let mut checked = selected_ids.iter().any(|x| x == id);
                                    if ui.checkbox(&mut checked, label).changed() {
                                        if checked {
                                            if !selected_ids.iter().any(|x| x == id) {
                                                selected_ids.push(id.clone());
                                            }
                                        } else {
                                            selected_ids.retain(|x| x != id);
                                        }
                                        changed = true;
                                    }
                                });
                            }
                        }
                    });
            } else {
                let matched: Vec<usize> = options
                    .iter()
                    .enumerate()
                    .filter(|(_, (id, label))| {
                        contains_ci(label, &q_trimmed) || contains_ci(id, &q_trimmed)
                    })
                    .map(|(i, _)| i)
                    .collect();
                let total = matched.len();
                ScrollArea::vertical()
                    .id_salt(popup_id.with("scroll_f"))
                    .max_height(200.0)
                    .show_rows(ui, row_h, total.max(1), |ui, row_range| {
                        if total == 0 {
                            ui.weak("无匹配项");
                            return;
                        }
                        for row_idx in row_range {
                            if let Some(&opt_idx) = matched.get(row_idx) {
                                if let Some((id, label)) = options.get(opt_idx) {
                                    ui.push_id(opt_idx, |ui| {
                                        let mut checked = selected_ids.iter().any(|x| x == id);
                                        if ui.checkbox(&mut checked, label).changed() {
                                            if checked {
                                                if !selected_ids.iter().any(|x| x == id) {
                                                    selected_ids.push(id.clone());
                                                }
                                            } else {
                                                selected_ids.retain(|x| x != id);
                                            }
                                            changed = true;
                                        }
                                    });
                                }
                            }
                        }
                    });
            }
        },
    );
    changed
}

fn show_lesson_attributes_bar(
    ui: &mut Ui,
    lesson: &mut Lesson,
    lesson_prereq_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    attr_bar_open_by_kind: &mut HashMap<String, bool>,
    focus_name_requested: &mut bool,
    pending_template_switch: &mut Option<(String, TemplateType)>,
) -> EditorMutation {
    let mut mutation = EditorMutation::default();
    let tpl_str = lesson.template_type().as_str();
    let default_open = attr_bar_open_by_kind
        .iter()
        .find(|(k, _)| k.strip_prefix("lesson_") == Some(tpl_str))
        .map(|(_, v)| *v)
        .unwrap_or(false);
    let force_open = if *focus_name_requested {
        Some(true)
    } else {
        None
    };
    let resp = inset_panel(ui, |ui| {
        let field_w = clamped_field_width(ui, 420.0, 120.0);
        egui::CollapsingHeader::new("节点属性与依赖（ID / 名称 / 描述 / 模板 / 先修 / 语法）")
            .id_salt(("lesson_attr_hdr", tpl_str))
            .default_open(default_open)
            .open(force_open)
            .show(ui, |ui| {
                egui::Grid::new("lesson_attr_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("ID (不可变):");
                        ui.monospace(&lesson.id);
                        ui.end_row();

                        ui.label("名称:");
                        let name_resp =
                            ui.add(TextEdit::singleline(&mut lesson.name).desired_width(field_w));
                        if *focus_name_requested {
                            name_resp.request_focus();
                            *focus_name_requested = false;
                        }
                        if name_resp.changed() {
                            mutation.edited = true;
                            mutation.structure_changed = true;
                        }
                        ui.end_row();

                        ui.label("描述:");
                        if ui
                            .add(
                                TextEdit::multiline(&mut lesson.description)
                                    .desired_rows(2)
                                    .desired_width(field_w),
                            )
                            .changed()
                        {
                            mutation.edited = true;
                        }
                        ui.end_row();

                        ui.label("模板:");
                        let mut cur_tpl = lesson.template_type();
                        let prev_tpl = cur_tpl;
                        ComboBox::from_id_salt("lesson_tpl_combo")
                            .selected_text(format!("{} ({})", cur_tpl.label(), cur_tpl.as_str()))
                            .show_ui(ui, |ui| {
                                for tpl in TemplateType::ALL {
                                    ui.selectable_value(
                                        &mut cur_tpl,
                                        *tpl,
                                        format!("{} ({})", tpl.label(), tpl.as_str()),
                                    );
                                }
                            });
                        if cur_tpl != prev_tpl {
                            *pending_template_switch = Some((lesson.id.clone(), cur_tpl));
                        }
                        ui.end_row();

                        ui.label("先修课时 (同 Unit 兄弟):");
                        ui.vertical(|ui| {
                            if render_id_checklist(
                                ui,
                                &mut lesson.prerequisite_lesson_ids,
                                lesson_prereq_opts,
                                "lesson_prereq_combo",
                            ) {
                                mutation.edited = true;
                            }
                        });
                        ui.end_row();

                        ui.label("关联语法点 (content.linkedGrammarPointIds):");
                        let mut linked_gp: Vec<String> = lesson
                            .content
                            .get("linkedGrammarPointIds")
                            .or_else(|| lesson.extra.get("linkedGrammarPointIds"))
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(ToString::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        ui.vertical(|ui| {
                            if render_id_checklist(
                                ui,
                                &mut linked_gp,
                                grammar_opts,
                                "lesson_grammar_combo",
                            ) {
                                // Always canonicalize into `lesson.content["linkedGrammarPointIds"]`
                                lesson.extra.remove("linkedGrammarPointIds");
                                if linked_gp.is_empty() {
                                    lesson.content.remove("linkedGrammarPointIds");
                                } else {
                                    lesson.content.insert(
                                        "linkedGrammarPointIds".to_string(),
                                        Value::Array(
                                            linked_gp.into_iter().map(Value::String).collect(),
                                        ),
                                    );
                                }
                                mutation.edited = true;
                            }
                        });
                        ui.end_row();
                    });
            })
    });
    let is_open = resp.openness > 0.5;
    if is_open != default_open {
        attr_bar_open_by_kind.insert(format!("lesson_{tpl_str}"), is_open);
    }
    mutation
}

/// Canonical `reviewPolicy` editor matching Flutter `ReviewPolicy` (`minItems`, `maxItems`, `typeWeights`)
/// and `retired-python-gui/src/widgets/lesson_editor.py:645-750` / `lesson_blueprint.py:553-591`.
#[allow(dead_code)]
pub fn show_review_policy_editor(ui: &mut Ui, lesson: &mut Lesson) {
    let _ = show_review_policy_editor_tracked(ui, lesson);
}

fn show_review_policy_editor_tracked(ui: &mut Ui, lesson: &mut Lesson) -> bool {
    let mut edited = false;
    let pool_len = lesson.item_count();
    egui::CollapsingHeader::new(format!("复习抽题策略 (reviewPolicy · 题池 {pool_len} 题)"))
        .id_salt(("review_policy", lesson.id.as_str()))
        .default_open(true)
        .show(ui, |ui| {
            let has_policy = lesson.content.get("reviewPolicy").is_some_and(Value::is_object);
            if !has_policy {
                if ui.small_button("+ 启用随机复习抽题策略 (reviewPolicy)").clicked() {
                    let max_i = pool_len.clamp(1, 15);
                    let min_i = max_i.clamp(1, 10);
                    lesson.content.insert(
                        "reviewPolicy".to_string(),
                        json!({
                            "minItems": min_i,
                            "maxItems": max_i,
                            "typeWeights": {}
                        }),
                    );
                    edited = true;
                }
                return;
            }
            let mut remove_policy = false;
            if let Some(rp) = lesson
                .content
                .get_mut("reviewPolicy")
                .and_then(Value::as_object_mut)
            {
                // Clean up any legacy invented keys only if extra keys exist (zero work on clean objects).
                if rp.len() > 3 {
                    for legacy_k in [
                        "mode",
                        "targetCount",
                        "recentWeight",
                        "weakWeight",
                        "includeUnitIds",
                        "includeLessonIds",
                    ] {
                        if rp.remove(legacy_k).is_some() {
                            edited = true;
                        }
                    }
                }
                let max_cap = pool_len.max(1) as i64;
                let mut min_items = rp
                    .get("minItems")
                    .and_then(Value::as_i64)
                    .unwrap_or(max_cap.min(10))
                    .clamp(1, max_cap);
                let mut max_items = rp
                    .get("maxItems")
                    .and_then(Value::as_i64)
                    .unwrap_or(max_cap.min(15))
                    .clamp(min_items, max_cap);

                egui::Grid::new("review_policy_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("最少抽题数 (minItems):");
                        if ui
                            .add(egui::DragValue::new(&mut min_items).range(1..=max_cap))
                            .changed()
                        {
                            if max_items < min_items {
                                max_items = min_items;
                            }
                            rp.insert("minItems".to_string(), json!(min_items));
                            rp.insert("maxItems".to_string(), json!(max_items));
                            edited = true;
                        }
                        ui.end_row();

                        ui.label("最多抽题数 (maxItems):");
                        if ui
                            .add(egui::DragValue::new(&mut max_items).range(min_items..=max_cap))
                            .changed()
                        {
                            rp.insert("minItems".to_string(), json!(min_items));
                            rp.insert("maxItems".to_string(), json!(max_items));
                            edited = true;
                        }
                        ui.end_row();

                        ui.label("题型抽样权重 (typeWeights):");
                        ui.vertical(|ui| {
                            let mut add_weight_key: Option<&'static str> = None;
                            if let Some(wmap) =
                                rp.get_mut("typeWeights").and_then(Value::as_object_mut)
                            {
                                let mut to_remove: Option<String> = None;
                                for (k, v) in wmap.iter_mut() {
                                    let mut w = v.as_f64().unwrap_or(1.0);
                                    ui.horizontal(|ui| {
                                        if let Some(it) = InteractionType::from_str_opt(k) {
                                            ui.label(format!("{} ({k})", it.label()));
                                        } else {
                                            ui.label(k.as_str());
                                        }
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut w)
                                                    .speed(0.1)
                                                    .range(0.1..=10.0),
                                            )
                                            .changed()
                                        {
                                            *v = json!((w * 100.0).round() / 100.0);
                                            edited = true;
                                        }
                                        if ui.small_button("✕").clicked() {
                                            to_remove = Some(k.clone());
                                        }
                                    });
                                }
                                if let Some(rk) = to_remove {
                                    wmap.remove(&rk);
                                    edited = true;
                                }
                                ui.menu_button("+ 添加题型权重", |ui| {
                                    for it in InteractionType::ALL {
                                        let k = it.as_str();
                                        if !wmap.contains_key(k)
                                            && ui
                                                .button(format!("{} ({k})", it.label()))
                                                .clicked()
                                        {
                                            add_weight_key = Some(k);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            } else {
                                ui.menu_button("+ 添加题型权重", |ui| {
                                    for it in InteractionType::ALL {
                                        let k = it.as_str();
                                        if ui.button(format!("{} ({k})", it.label())).clicked() {
                                            add_weight_key = Some(k);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            if let Some(k) = add_weight_key {
                                let weights_obj = rp
                                    .entry("typeWeights".to_string())
                                    .or_insert_with(|| json!({}));
                                if let Some(wmap) = weights_obj.as_object_mut() {
                                    wmap.insert(k.to_string(), json!(1.0));
                                    edited = true;
                                }
                            }
                        });
                        ui.end_row();
                    });
                if pool_len == 0 {
                    ui.colored_label(
                        crate::theme::WARN_AMBER,
                        "⚠ 当前题池为空，校验要求 1 <= minItems <= maxItems <= 题池数。",
                    );
                }
                if ui.small_button("移除 reviewPolicy").clicked() {
                    remove_policy = true;
                }
            }
            if remove_policy {
                lesson.content.remove("reviewPolicy");
                edited = true;
            }
        });
    edited
}

#[allow(clippy::too_many_arguments)]
fn show_lesson_content_form(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &ResourceLookup<'_>,
    add_item_type: &mut InteractionType,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) -> EditorMutation {
    let mut mutation = EditorMutation::default();
    let container_key = if lesson.content.contains_key("subLessons") {
        "subLessons"
    } else if lesson.content.contains_key("listeningPhases") {
        "listeningPhases"
    } else if lesson.content.contains_key("pages") || lesson.template_type() == TemplateType::Guide {
        "pages"
    } else if lesson.template_type() == TemplateType::Reading
        || lesson.template_type() == TemplateType::Dialogue
        || lesson.content.contains_key("stages")
    {
        // Reading & Dialogue lessons store comprehension/dialogue items in `stages`, NEVER as a `readingPassage` array!
        "stages"
    } else {
        let pk = lesson.template_type().primary_content_key();
        if pk == "readingPassage" || pk == "dialogueScene" {
            "stages"
        } else {
            pk
        }
    };

    if container_key == "pages" {
        let count = lesson
            .content
            .get("pages")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0);
        ui.label(
            RichText::new(format!(
                "📖 分页导览 (guide)：共 {count} 页（可在「🎨 蓝图」中可视化编排分页，或在「JSON 视图」中编辑 blocks）"
            ))
            .strong(),
        );
        if let Some(pages) = lesson.content.get_mut("pages").and_then(Value::as_array_mut) {
            for (idx, page) in pages.iter_mut().enumerate() {
                let header = {
                    let title = page
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("(未命名页)");
                    format!("第 {} 页 · {}", idx + 1, title)
                };
                egui::CollapsingHeader::new(header)
                    .id_salt(("guide_page", idx))
                    .show(ui, |ui| {
                        if let Some(obj) = page.as_object_mut() {
                            if edit_string_field(ui, obj, "title", "标题") {
                                mutation.edited = true;
                            }
                            if edit_string_field(ui, obj, "kicker", "眉标") {
                                mutation.edited = true;
                            }
                            if edit_string_field(ui, obj, "intro", "导语") {
                                mutation.edited = true;
                            }
                        }
                    });
            }
        }
        return mutation;
    }

    let is_mastery_capped = lesson.template_type() == TemplateType::Mastery
        && lesson
            .content
            .get("stages")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "内容容器: {} ({container_key})",
                crate::i18n::layer_label(container_key)
            ))
            .strong(),
        );
        if ui
            .add_enabled(!is_mastery_capped, egui::Button::new("➕ 新增容器分组"))
            .on_disabled_hover_text("精通课 (mastery) 规范限定为单一阶段")
            .clicked()
        {
            let entry = lesson
                .content
                .entry(container_key.to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = entry.as_array_mut() {
                let n = arr.len() + 1;
                if container_key == "subLessons" {
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("sl"),
                        "name": format!("教学环节 {n}"),
                        "stages": [{
                            "id": CourseBundle::next_short_id("st"),
                            "name": "阶段 1",
                            "items": []
                        }]
                    }));
                } else if container_key == "listeningPhases" {
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("lp"),
                        "name": format!("听力阶段 {n}"),
                        "type": "dialogue",
                        "audioAsset": "",
                        "transcript": "",
                        "items": []
                    }));
                } else {
                    arr.push(json!({
                        "id": CourseBundle::next_short_id("st"),
                        "name": format!("阶段 {n}"),
                        "items": []
                    }));
                }
                mutation.edited = true;
                mutation.structure_changed = true;
            }
        }
    });
    ui.add_space(4.0);

    let Some(containers) = lesson
        .content
        .get_mut(container_key)
        .and_then(Value::as_array_mut)
    else {
        ui.label("暂无内容容器，可点击「新增容器分组」创建。");
        return mutation;
    };

    let mut delete_container_idx: Option<usize> = None;

    for (c_idx, container) in containers.iter_mut().enumerate() {
        let (header_text, has_nested_stages) = {
            let c_title = container
                .get("title")
                .or_else(|| container.get("name"))
                .or_else(|| container.get("phaseType"))
                .and_then(Value::as_str)
                .unwrap_or("未命名分组");
            let has_nested = container
                .get("stages")
                .and_then(Value::as_array)
                .is_some();
            let item_len: usize = if let Some(sts) = container.get("stages").and_then(Value::as_array)
            {
                sts.iter()
                    .filter_map(|s| s.get("items").and_then(Value::as_array))
                    .map(Vec::len)
                    .sum()
            } else {
                container
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|a| a.len())
                    .unwrap_or(0)
            };
            (format!("🧩 #{c_idx} {c_title} ({item_len} 题)"), has_nested)
        };

        egui::CollapsingHeader::new(header_text)
            .id_salt(("container", container_key, c_idx))
            .default_open(c_idx == 0)
            .show(ui, |ui| {
                if has_nested_stages || container_key == "subLessons" {
                    ui.horizontal(|ui| {
                        if ui.button("➕ 新增阶段 (stage)").clicked() {
                            if let Some(obj) = container.as_object_mut() {
                                let sts = obj
                                    .entry("stages".to_string())
                                    .or_insert_with(|| json!([]));
                                if let Some(arr) = sts.as_array_mut() {
                                    let sn = arr.len() + 1;
                                    arr.push(json!({
                                        "id": format!("st-{c_idx}-{sn}"),
                                        "name": format!("阶段 {sn}"),
                                        "items": []
                                    }));
                                    mutation.edited = true;
                                    mutation.structure_changed = true;
                                }
                            }
                        }
                        if ui.button("🗑 删除此子课").clicked() {
                            delete_container_idx = Some(c_idx);
                        }
                    });
                    if let Some(stages) = container.get_mut("stages").and_then(Value::as_array_mut) {
                        let mut del_st: Option<usize> = None;
                        for (s_idx, st) in stages.iter_mut().enumerate() {
                            let st_header = {
                                let st_name = st
                                    .get("name")
                                    .or_else(|| st.get("title"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("未命名阶段");
                                let st_cnt = st
                                    .get("items")
                                    .and_then(Value::as_array)
                                    .map(Vec::len)
                                    .unwrap_or(0);
                                format!("▸ 阶段 {} · {} ({st_cnt} 题)", s_idx + 1, st_name)
                            };
                            egui::CollapsingHeader::new(st_header)
                                .id_salt(("sub_stage", c_idx, s_idx))
                                .default_open(s_idx == 0)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ComboBox::from_id_salt(("add_item", c_idx, s_idx))
                                            .selected_text(format!(
                                                "{} ({})",
                                                add_item_type.label(),
                                                add_item_type.as_str()
                                            ))
                                            .show_ui(ui, |ui| {
                                                for t in InteractionType::ALL {
                                                    ui.selectable_value(
                                                        add_item_type,
                                                        *t,
                                                        format!("{} ({})", t.label(), t.as_str()),
                                                    );
                                                }
                                            });
                                        if ui.button("➕ 添加题目").clicked() {
                                            if let Some(so) = st.as_object_mut() {
                                                let items = so
                                                    .entry("items".to_string())
                                                    .or_insert_with(|| json!([]));
                                                if let Some(arr) = items.as_array_mut() {
                                                    arr.push(add_item_type.default_item_json());
                                                    mutation.edited = true;
                                                    mutation.structure_changed = true;
                                                }
                                            }
                                        }
                                        if ui.small_button("🗑 删除阶段").clicked() {
                                            del_st = Some(s_idx);
                                        }
                                    });
                                    if let Some(items) =
                                        st.get_mut("items").and_then(Value::as_array_mut)
                                    {
                                        let m = render_items_list(
                                            ui,
                                            items,
                                            &format!("{c_idx}_{s_idx}"),
                                            res,
                                            course_dir,
                                            media_err,
                                        );
                                        mutation.merge(m);
                                    }
                                });
                        }
                        if let Some(i) = del_st {
                            stages.remove(i);
                            mutation.edited = true;
                            mutation.structure_changed = true;
                        }
                    }
                    return;
                }

                ui.horizontal(|ui| {
                    ComboBox::from_id_salt(("add_item_type", c_idx))
                        .selected_text(format!(
                            "{} ({})",
                            add_item_type.label(),
                            add_item_type.as_str()
                        ))
                        .show_ui(ui, |ui| {
                            for t in InteractionType::ALL {
                                ui.selectable_value(
                                    add_item_type,
                                    *t,
                                    format!("{} ({})", t.label(), t.as_str()),
                                );
                            }
                        });
                    if ui.button("➕ 添加题目").clicked() {
                        if let Some(obj) = container.as_object_mut() {
                            let items = obj
                                .entry("items".to_string())
                                .or_insert_with(|| json!([]));
                            if let Some(arr) = items.as_array_mut() {
                                arr.push(add_item_type.default_item_json());
                                mutation.edited = true;
                                mutation.structure_changed = true;
                            }
                        }
                    }
                    if ui.button("🗑 删除此分组").clicked() {
                        delete_container_idx = Some(c_idx);
                    }
                });

                if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                    let m = render_items_list(
                        ui,
                        items,
                        &format!("{c_idx}"),
                        res,
                        course_dir,
                        media_err,
                    );
                    mutation.merge(m);
                }
            });
    }

    if let Some(idx) = delete_container_idx {
        containers.remove(idx);
        mutation.edited = true;
        mutation.structure_changed = true;
    }
    mutation
}

#[allow(clippy::too_many_arguments)]
fn render_items_list(
    ui: &mut Ui,
    items: &mut Vec<Value>,
    salt_prefix: &str,
    res: &ResourceLookup<'_>,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) -> EditorMutation {
    let mut mutation = EditorMutation::default();
    let p = palette(ui.ctx());
    let is_dark = p.bg.r() < 128;
    let mut op: Option<(usize, ItemOp)> = None;
    for (i_idx, item) in items.iter_mut().enumerate() {
        let rt_enum = item
            .get("runtimeType")
            .and_then(Value::as_str)
            .and_then(InteractionType::from_str_opt);
        let item_accent = rt_enum
            .map(|it| interaction_category_color(it, is_dark))
            .unwrap_or(p.accent_text);

        accent_card(ui, item_accent, |ui| {
            {
                let rt_label = rt_enum.map(|t| t.label()).unwrap_or_else(|| {
                    item.get("runtimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                });
                let raw_preview = item
                    .get("prompt")
                    .or_else(|| item.get("sentence"))
                    .or_else(|| item.get("source"))
                    .or_else(|| item.get("wordId"))
                    .or_else(|| item.get("statement"))
                    .or_else(|| item.get("targetText"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let preview = truncate_preview(raw_preview, 48);

                responsive_action_row(
                    ui,
                    380.0,
                    |ui| {
                        soft_badge(ui, &format!("#{} · {}", i_idx + 1, rt_label), item_accent);
                        ui.add(
                            egui::Label::new(RichText::new(preview).strong().color(p.text))
                                .truncate(),
                        );
                    },
                    |ui| {
                        if icon_only_button(ui, Icon::Trash, 14.0, false)
                            .on_hover_text("删除题目")
                            .clicked()
                        {
                            op = Some((i_idx, ItemOp::Delete));
                        }
                        if icon_only_button(ui, Icon::ChevronDown, 14.0, false)
                            .on_hover_text("下移")
                            .clicked()
                        {
                            op = Some((i_idx, ItemOp::MoveDown));
                        }
                        if icon_only_button(ui, Icon::ChevronUp, 14.0, false)
                            .on_hover_text("上移")
                            .clicked()
                        {
                            op = Some((i_idx, ItemOp::MoveUp));
                        }
                    },
                );
            }

            if let (Some(rt), Some(obj)) = (rt_enum, item.as_object_mut()) {
                let active_rt = rt.as_str();
                egui::CollapsingHeader::new("展开编辑字段")
                    .id_salt(("item", salt_prefix, i_idx))
                    .default_open(false)
                    .show(ui, |ui| {
                        for spec in rt.field_specs() {
                            if edit_spec_field_with_rt(
                                ui,
                                obj,
                                active_rt,
                                spec.name,
                                spec.required,
                                spec.kind,
                                res,
                                ("f", salt_prefix, i_idx, spec.name),
                                course_dir,
                                media_err,
                            ) {
                                mutation.edited = true;
                            }
                        }
                    });
            }
        });
        ui.add_space(4.0);
    }

    if let Some((idx, kind)) = op {
        match kind {
            ItemOp::Delete => {
                items.remove(idx);
                mutation.edited = true;
                mutation.structure_changed = true;
            }
            ItemOp::MoveUp if idx > 0 => {
                items.swap(idx, idx - 1);
                mutation.edited = true;
            }
            ItemOp::MoveDown if idx + 1 < items.len() => {
                items.swap(idx, idx + 1);
                mutation.edited = true;
            }
            _ => {}
        }
    }
    mutation
}

enum ItemOp {
    Delete,
    MoveUp,
    MoveDown,
}

fn edit_string_field(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    label: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{label}:"));
        let w = clamped_field_width(ui, 380.0, 20.0);
        if edit_json_str_singleline(ui, obj, key, w, None, false) {
            changed = true;
        }
    });
    changed
}

/// Reusable full 17-type schema interaction item editor (shared across Lesson Form,
/// Blueprint inline cards, Teacher authoring cards, and Resource Grammar Practice popup).
#[allow(clippy::too_many_arguments)]
pub fn show_interaction_item_editor(
    ui: &mut Ui,
    item: &mut Value,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    salt_prefix: &str,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) -> bool {
    let res = ResourceLookup::from_slices(vocab_opts, expr_opts, grammar_opts);
    show_interaction_item_editor_indexed(ui, item, &res, salt_prefix, course_dir, media_err, false)
}

/// Same editor as `show_interaction_item_editor`, optionally hiding optional technical fields
/// via `crate::i18n::is_teacher_hidden_field` in simplified Teacher authoring mode.
#[allow(clippy::too_many_arguments)]
pub fn show_interaction_item_editor_simplified(
    ui: &mut Ui,
    item: &mut Value,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
    salt_prefix: &str,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
    hide_technical_fields: bool,
) -> bool {
    let res = ResourceLookup::from_slices(vocab_opts, expr_opts, grammar_opts);
    show_interaction_item_editor_indexed(
        ui,
        item,
        &res,
        salt_prefix,
        course_dir,
        media_err,
        hide_technical_fields,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_interaction_item_editor_indexed(
    ui: &mut Ui,
    item: &mut Value,
    res: &ResourceLookup<'_>,
    salt_prefix: &str,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
    hide_technical_fields: bool,
) -> bool {
    let mut mutated = false;
    let rt_str = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("multipleChoice");
    let mut cur_it =
        InteractionType::from_str_opt(rt_str).unwrap_or(InteractionType::MultipleChoice);
    let prev_it = cur_it;

    ui.horizontal(|ui| {
        ui.label("题型:");
        ComboBox::from_id_salt((salt_prefix, "rt"))
            .selected_text(format!("{} ({})", cur_it.label(), cur_it.as_str()))
            .show_ui(ui, |ui| {
                for cand in InteractionType::ALL {
                    ui.selectable_value(
                        &mut cur_it,
                        *cand,
                        format!("{} ({})", cand.label(), cand.as_str()),
                    );
                }
            });
    });
    if cur_it != prev_it {
        *item = switch_runtime_type(item, cur_it);
        mutated = true;
    }

    if let Some(obj) = item.as_object_mut() {
        let active_rt = cur_it.as_str();
        for spec in cur_it.field_specs() {
            if hide_technical_fields
                && !spec.required
                && crate::i18n::is_teacher_hidden_field(spec.name)
            {
                continue;
            }
            if edit_spec_field_with_rt(
                ui,
                obj,
                active_rt,
                spec.name,
                spec.required,
                spec.kind,
                res,
                ("shared", salt_prefix, spec.name),
                course_dir,
                media_err,
            ) {
                mutated = true;
            }
        }
    }
    mutated
}

#[allow(clippy::too_many_arguments)]
fn edit_spec_field_with_rt(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    runtime_type: &str,
    name: &str,
    required: bool,
    kind: FieldKind,
    res: &ResourceLookup<'_>,
    salt: impl std::hash::Hash,
    course_dir: Option<&Path>,
    media_err: &mut Option<String>,
) -> bool {
    let mut field_changed = false;
    let display_zh = field_display_label(runtime_type, name);
    let label = if required {
        format!("{display_zh} *")
    } else {
        display_zh
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label))
            .on_hover_text(format!("JSON 字段: {name}"));
        match kind {
            FieldKind::String => {
                let is_multiline_code =
                    matches!(name, "frontHtml" | "backHtml" | "css" | "transcript");
                let is_audio = name.eq_ignore_ascii_case("audioAsset");
                let is_image = name.eq_ignore_ascii_case("imageAsset");
                let is_media_field = is_audio || is_image;

                if is_media_field {
                    // Preserve previous value only for media fields so unsafe paths can be cleanly rejected.
                    let w = clamped_field_width(ui, 340.0, 76.0);
                    let mut remove_key = false;
                    let mut had_str = false;
                    if let Some(Value::String(s)) = obj.get_mut(name) {
                        had_str = true;
                        let prev = s.clone();
                        if ui.add(TextEdit::singleline(s).desired_width(w)).changed() {
                            if !s.trim().is_empty() {
                                if let Err(err) = reject_unsafe_media_value(s) {
                                    *s = prev;
                                    *media_err = Some(err);
                                    return;
                                }
                            }
                            if s.is_empty() && !required {
                                remove_key = true;
                            }
                            field_changed = true;
                        }
                    }
                    if remove_key {
                        obj.remove(name);
                    } else if !had_str {
                        let mut tmp = String::new();
                        if ui
                            .add(TextEdit::singleline(&mut tmp).desired_width(w))
                            .changed()
                        {
                            if !tmp.trim().is_empty() {
                                if let Err(err) = reject_unsafe_media_value(&tmp) {
                                    *media_err = Some(err);
                                    return;
                                }
                            }
                            if !tmp.is_empty() || required {
                                obj.insert(name.to_string(), Value::String(tmp));
                            }
                            field_changed = true;
                        }
                    }
                } else if is_multiline_code {
                    let w = clamped_width(ui, 420.0, 140.0);
                    if edit_json_str_multiline(ui, obj, name, 3, w, None, true, !required) {
                        field_changed = true;
                    }
                } else {
                    let w = clamped_field_width(ui, 340.0, 12.0);
                    if edit_json_str_singleline(ui, obj, name, w, None, !required) {
                        field_changed = true;
                    }
                }

                // Media picker buttons for audioAsset / imageAsset
                if is_audio {
                    if ui
                        .small_button("选音频")
                        .on_hover_text("选择本地音频并安全拷入 media/audio/")
                        .clicked()
                    {
                        match pick_course_media_file(course_dir, MediaKind::Audio, Some("audio")) {
                            Ok(Some(rel)) => {
                                obj.insert(name.to_string(), Value::String(rel));
                                field_changed = true;
                            }
                            Ok(None) => {}
                            Err(e) => *media_err = Some(format!("音频导入失败: {e}")),
                        }
                    }
                } else if is_image
                    && ui
                        .small_button("选图片")
                        .on_hover_text("选择本地图片并安全拷入 media/images/")
                        .clicked()
                {
                    match pick_course_media_file(course_dir, MediaKind::Image, Some("images")) {
                        Ok(Some(rel)) => {
                            obj.insert(name.to_string(), Value::String(rel));
                            field_changed = true;
                        }
                        Ok(None) => {}
                        Err(e) => *media_err = Some(format!("图片导入失败: {e}")),
                    }
                }
            }
            FieldKind::Int => {
                let mut v = obj.get(name).and_then(Value::as_i64).unwrap_or(0);
                if ui.add(egui::DragValue::new(&mut v)).changed() {
                    obj.insert(name.to_string(), json!(v));
                    field_changed = true;
                }
            }
            FieldKind::Bool => {
                let mut b = obj.get(name).and_then(Value::as_bool).unwrap_or(false);
                if ui.checkbox(&mut b, "").changed() {
                    obj.insert(name.to_string(), Value::Bool(b));
                    field_changed = true;
                }
            }
            FieldKind::StringList => {
                let is_audio_list = matches!(
                    name,
                    "audioAssets" | "frontAudioAssets" | "backAudioAssets"
                );
                let is_image_list = matches!(
                    name,
                    "imageAssets" | "frontImageAssets" | "backImageAssets"
                );
                let is_media_list = is_audio_list || is_image_list;
                let mut add_empty = false;
                let mut swap_pair = None;
                let mut rm_idx = None;
                ui.vertical(|ui| {
                    if let Some(arr) = obj.get_mut(name).and_then(Value::as_array_mut) {
                        let len = arr.len();
                        for (idx, val) in arr.iter_mut().enumerate() {
                            ui.horizontal_wrapped(|ui| {
                                let w = clamped_field_width(
                                    ui,
                                    280.0,
                                    if is_media_list { 128.0 } else { 96.0 },
                                );
                                match val {
                                    Value::String(s) => {
                                        let prev_val = if is_media_list {
                                            Some(s.clone())
                                        } else {
                                            None
                                        };
                                        if ui
                                            .add(TextEdit::singleline(s).desired_width(w))
                                            .changed()
                                        {
                                            if is_media_list && !s.trim().is_empty() {
                                                if let Err(err) = reject_unsafe_media_value(s) {
                                                    if let Some(pv) = prev_val {
                                                        *s = pv;
                                                    }
                                                    *media_err = Some(err);
                                                } else {
                                                    field_changed = true;
                                                }
                                            } else {
                                                field_changed = true;
                                            }
                                        }
                                    }
                                    _ => {
                                        let mut tmp = val.as_str().unwrap_or("").to_string();
                                        if ui
                                            .add(TextEdit::singleline(&mut tmp).desired_width(w))
                                            .changed()
                                        {
                                            *val = Value::String(tmp);
                                            field_changed = true;
                                        }
                                    }
                                }
                                if is_media_list
                                    && icon_only_button(ui, Icon::FolderOpen, 13.5, false)
                                        .on_hover_text("选择媒体文件")
                                        .clicked()
                                {
                                    let (mk, sub) = if is_audio_list {
                                        (MediaKind::Audio, "audio")
                                    } else {
                                        (MediaKind::Image, "images")
                                    };
                                    match pick_course_media_file(course_dir, mk, Some(sub)) {
                                        Ok(Some(rel)) => {
                                            *val = Value::String(rel);
                                            field_changed = true;
                                        }
                                        Ok(None) => {}
                                        Err(e) => *media_err = Some(format!("媒体导入失败: {e}")),
                                    }
                                }
                                if idx > 0
                                    && icon_only_button(ui, Icon::ChevronUp, 13.5, false)
                                        .on_hover_text("上移")
                                        .clicked()
                                {
                                    swap_pair = Some((idx - 1, idx));
                                }
                                if idx + 1 < len
                                    && icon_only_button(ui, Icon::ChevronDown, 13.5, false)
                                        .on_hover_text("下移")
                                        .clicked()
                                {
                                    swap_pair = Some((idx, idx + 1));
                                }
                                if icon_only_button(ui, Icon::Trash, 13.5, false)
                                    .on_hover_text("删除")
                                    .clicked()
                                {
                                    rm_idx = Some(idx);
                                }
                            });
                        }
                        if let Some((a, b)) = swap_pair {
                            arr.swap(a, b);
                            field_changed = true;
                        } else if let Some(i) = rm_idx {
                            arr.remove(i);
                            field_changed = true;
                        }
                    }
                    if ui.small_button("+ 添加项").clicked() {
                        add_empty = true;
                    }
                });
                if add_empty {
                    let entry = obj
                        .entry(name.to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Some(arr) = entry.as_array_mut() {
                        arr.push(Value::String(String::new()));
                    } else {
                        *entry = Value::Array(vec![Value::String(String::new())]);
                    }
                    field_changed = true;
                }
            }
            FieldKind::IntList => {
                let mut joined = String::new();
                if let Some(arr) = obj.get(name).and_then(Value::as_array) {
                    use std::fmt::Write as _;
                    for (idx, n) in arr.iter().filter_map(Value::as_i64).enumerate() {
                        if idx > 0 {
                            joined.push_str(", ");
                        }
                        let _ = write!(&mut joined, "{n}");
                    }
                }
                let w = clamped_width(ui, 220.0, 110.0);
                if ui
                    .add(
                        TextEdit::singleline(&mut joined)
                            .desired_width(w)
                            .hint_text("逗号分隔整数，如 0, 2"),
                    )
                    .changed()
                {
                    let vec: Vec<Value> = joined
                        .split(',')
                        .filter_map(|p| p.trim().parse::<i64>().ok())
                        .map(|n| json!(n))
                        .collect();
                    obj.insert(name.to_string(), Value::Array(vec));
                    field_changed = true;
                }
            }
            FieldKind::RefWord | FieldKind::RefExpression | FieldKind::RefGrammar => {
                let (opts, idx_map) = match kind {
                    FieldKind::RefWord => (res.vocab_opts, res.vocab_idx),
                    FieldKind::RefExpression => (res.expr_opts, res.expr_idx),
                    FieldKind::RefGrammar => (res.grammar_opts, res.grammar_idx),
                    _ => (&[][..], None),
                };
                let cur_str = obj.get(name).and_then(Value::as_str).unwrap_or("");
                let display = lookup_resource_label(opts, idx_map, cur_str, "(无)");
                let cw = clamped_width(ui, 300.0, 130.0);
                let next_val = searchable_ref_picker(ui, salt, cur_str, display, opts, cw, true);
                if let Some(cur) = next_val {
                    if cur != cur_str {
                        if cur.is_empty() && !required {
                            obj.remove(name);
                        } else {
                            obj.insert(name.to_string(), Value::String(cur));
                        }
                        field_changed = true;
                    }
                }
            }
        }
    });
    field_changed
}

// ---------------------------------------------------------------------------
// Shared zero-allocation in-place JSON editing & virtualized picker helpers
// ---------------------------------------------------------------------------

#[inline]
fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h
            .windows(n.len())
            .any(|w| w.iter().zip(n.iter()).all(|(a, b)| a.to_ascii_lowercase() == *b));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn is_large_json(text: &str) -> bool {
    text.len() > LARGE_JSON_BYTES
        || text.lines().take(LARGE_JSON_LINES + 1).count() > LARGE_JSON_LINES
}

fn populate_json_lines(text: &str, lines_out: &mut Vec<String>) {
    lines_out.clear();
    if is_large_json(text) {
        lines_out.extend(text.lines().map(ToString::to_string));
    }
}

fn show_json_code_area(
    ui: &mut Ui,
    scroll_salt: &str,
    draft: &mut String,
    cached_lines: &mut Vec<String>,
    unlocked: &mut bool,
) {
    let p = palette(ui.ctx());
    let large = !cached_lines.is_empty() || is_large_json(draft);
    if large && !*unlocked {
        if cached_lines.is_empty() {
            populate_json_lines(draft, cached_lines);
        }
        let kb = (draft.len() as f64) / 1024.0;
        let line_count = cached_lines.len();
        accent_card(ui, p.warn, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "当前 JSON 较大（{kb:.1} KB · {line_count} 行），已启用虚拟化只读预览以保持流畅滚动。"
                    ))
                    .small()
                    .color(p.text_secondary),
                );
                if secondary_button(ui, Some(Icon::Pencil), "解锁全文编辑").clicked() {
                    *unlocked = true;
                }
            });
        });
        ui.add_space(4.0);
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
        ScrollArea::both()
            .id_salt((scroll_salt, "virt"))
            .show_rows(ui, row_h, line_count.max(1), |ui, row_range| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for idx in row_range {
                    if let Some(line) = cached_lines.get(idx) {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{:>5}", idx + 1))
                                    .monospace()
                                    .color(p.text_muted),
                            );
                            ui.label(RichText::new(line).monospace());
                        });
                    }
                }
            });
    } else {
        ScrollArea::vertical()
            .id_salt(scroll_salt)
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(draft)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(28),
                );
            });
    }
}

/// Edit a JSON string field in-place (zero per-frame `String` allocation when key exists).
pub(crate) fn edit_json_str_singleline(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    width: f32,
    hint: Option<&str>,
    remove_when_empty: bool,
) -> bool {
    let mut had_str = false;
    let mut changed = false;
    let mut should_remove = false;
    if let Some(Value::String(s)) = obj.get_mut(key) {
        had_str = true;
        let mut te = TextEdit::singleline(s).desired_width(width);
        if let Some(h) = hint {
            te = te.hint_text(h);
        }
        if ui.add(te).changed() {
            changed = true;
            should_remove = remove_when_empty && s.trim().is_empty();
        }
    }
    if had_str {
        if should_remove {
            obj.remove(key);
        }
        return changed;
    }
    let mut tmp = String::new();
    let mut te = TextEdit::singleline(&mut tmp).desired_width(width);
    if let Some(h) = hint {
        te = te.hint_text(h);
    }
    if ui.add(te).changed() {
        if !remove_when_empty || !tmp.trim().is_empty() {
            obj.insert(key.to_string(), Value::String(tmp));
        }
        return true;
    }
    false
}

/// Edit a JSON multiline string field in-place (zero per-frame `String` allocation when key exists).
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_json_str_multiline(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    rows: usize,
    width: f32,
    hint: Option<&str>,
    code_editor: bool,
    remove_when_empty: bool,
) -> bool {
    let mut had_str = false;
    let mut changed = false;
    let mut should_remove = false;
    if let Some(Value::String(s)) = obj.get_mut(key) {
        had_str = true;
        let mut te = TextEdit::multiline(s).desired_rows(rows).desired_width(width);
        if code_editor {
            te = te.code_editor();
        }
        if let Some(h) = hint {
            te = te.hint_text(h);
        }
        if ui.add(te).changed() {
            changed = true;
            should_remove = remove_when_empty && s.trim().is_empty();
        }
    }
    if had_str {
        if should_remove {
            obj.remove(key);
        }
        return changed;
    }
    let mut tmp = String::new();
    let mut te = TextEdit::multiline(&mut tmp)
        .desired_rows(rows)
        .desired_width(width);
    if code_editor {
        te = te.code_editor();
    }
    if let Some(h) = hint {
        te = te.hint_text(h);
    }
    if ui.add(te).changed() {
        if !remove_when_empty || !tmp.trim().is_empty() {
            obj.insert(key.to_string(), Value::String(tmp));
        }
        return true;
    }
    false
}

/// Edit a canonical JSON string field in-place when present, falling back to a legacy key if absent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_json_str_with_fallback_singleline(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    fallback_key: &str,
    width: f32,
    hint: Option<&str>,
    remove_when_empty: bool,
    remove_fallback_on_edit: bool,
) -> bool {
    if obj.get(key).is_some_and(Value::is_string) {
        let changed = edit_json_str_singleline(ui, obj, key, width, hint, remove_when_empty);
        if changed && remove_fallback_on_edit {
            obj.remove(fallback_key);
        }
        return changed;
    }
    let mut tmp = obj
        .get(fallback_key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut te = TextEdit::singleline(&mut tmp).desired_width(width);
    if let Some(h) = hint {
        te = te.hint_text(h);
    }
    if ui.add(te).changed() {
        if remove_fallback_on_edit {
            obj.remove(fallback_key);
        }
        if remove_when_empty && tmp.trim().is_empty() {
            obj.remove(key);
        } else {
            obj.insert(key.to_string(), Value::String(tmp));
        }
        return true;
    }
    false
}

/// Edit a canonical JSON multiline string field in-place when present, falling back to a legacy key if absent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_json_str_with_fallback_multiline(
    ui: &mut Ui,
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    fallback_key: &str,
    rows: usize,
    width: f32,
    hint: Option<&str>,
    remove_when_empty: bool,
    remove_fallback_on_edit: bool,
) -> bool {
    if obj.get(key).is_some_and(Value::is_string) {
        let changed =
            edit_json_str_multiline(ui, obj, key, rows, width, hint, false, remove_when_empty);
        if changed && remove_fallback_on_edit {
            obj.remove(fallback_key);
        }
        return changed;
    }
    let mut tmp = obj
        .get(fallback_key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut te = TextEdit::multiline(&mut tmp)
        .desired_rows(rows)
        .desired_width(width);
    if let Some(h) = hint {
        te = te.hint_text(h);
    }
    if ui.add(te).changed() {
        if remove_fallback_on_edit {
            obj.remove(fallback_key);
        }
        if remove_when_empty && tmp.trim().is_empty() {
            obj.remove(key);
        } else {
            obj.insert(key.to_string(), Value::String(tmp));
        }
        return true;
    }
    false
}

/// Fast virtualized searchable reference picker (`popup_below_widget` + inline search + `ScrollArea::show_rows`).
/// Renders O(visible) rows instead of 1,500+ ComboBox items per frame.
pub(crate) fn searchable_ref_picker(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    current_id: &str,
    display_text: &str,
    opts: &[(String, String)],
    width: f32,
    include_none: bool,
) -> Option<String> {
    let popup_id = ui.make_persistent_id(salt);
    let search_id = popup_id.with("ref_picker_q");
    let trigger_h = ui.spacing().interact_size.y;
    let btn_resp = ui.add_sized(
        egui::vec2(width, trigger_h),
        egui::Button::new(format!("{display_text} ▾")).truncate(),
    );
    if btn_resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let mut picked: Option<String> = None;
    let popup_w = width.clamp(260.0, 420.0);
    egui::popup_below_widget(
        ui,
        popup_id,
        &btn_resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(popup_w);
            ui.set_max_width(420.0);
            let mut query: String = ui
                .ctx()
                .data_mut(|d| d.get_temp::<String>(search_id).unwrap_or_default());
            ui.horizontal(|ui| {
                let te = ui.add(
                    TextEdit::singleline(&mut query)
                        .hint_text("搜索词条 / 译文 / ID...")
                        .desired_width((popup_w - 28.0).max(140.0)),
                );
                if btn_resp.clicked() {
                    te.request_focus();
                }
                if !query.is_empty() && ui.small_button("×").clicked() {
                    query.clear();
                }
            });
            ui.ctx().data_mut(|d| d.insert_temp(search_id, query.clone()));
            ui.add_space(2.0);

            let q_trimmed = query.trim().to_lowercase();
            let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
            let none_offset = usize::from(include_none);

            if q_trimmed.is_empty() {
                let total_rows = opts.len() + none_offset;
                ScrollArea::vertical()
                    .id_salt(popup_id.with("scroll"))
                    .max_height(220.0)
                    .show_rows(ui, row_h, total_rows.max(1), |ui, row_range| {
                        if total_rows == 0 {
                            ui.weak("（无候选项）");
                            return;
                        }
                        for row_idx in row_range {
                            ui.push_id(row_idx, |ui| {
                                if include_none && row_idx == 0 {
                                    if ui
                                        .selectable_label(current_id.is_empty(), "(无)")
                                        .clicked()
                                    {
                                        picked = Some(String::new());
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                } else if let Some((id, label)) = opts.get(row_idx - none_offset) {
                                    if ui.selectable_label(current_id == id, label).clicked() {
                                        picked = Some(id.clone());
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            });
                        }
                    });
            } else {
                let matched: Vec<usize> = opts
                    .iter()
                    .enumerate()
                    .filter(|(_, (id, label))| {
                        contains_ci(label, &q_trimmed) || contains_ci(id, &q_trimmed)
                    })
                    .map(|(i, _)| i)
                    .collect();
                let total_rows = matched.len() + none_offset;
                ScrollArea::vertical()
                    .id_salt(popup_id.with("scroll_f"))
                    .max_height(220.0)
                    .show_rows(ui, row_h, total_rows.max(1), |ui, row_range| {
                        if matched.is_empty() && !include_none {
                            ui.weak("无匹配项");
                            return;
                        }
                        for row_idx in row_range {
                            ui.push_id(row_idx, |ui| {
                                if include_none && row_idx == 0 {
                                    if ui
                                        .selectable_label(current_id.is_empty(), "(无)")
                                        .clicked()
                                    {
                                        picked = Some(String::new());
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                } else if let Some(&opt_idx) = matched.get(row_idx - none_offset) {
                                    if let Some((id, label)) = opts.get(opt_idx) {
                                        if ui.selectable_label(current_id == id, label).clicked() {
                                            picked = Some(id.clone());
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                }
                            });
                        }
                    });
            }
        },
    );
    picked
}

/// Fast virtualized searchable picker for adding a new reference ID to an existing JSON ID array
/// (excludes IDs already present in `existing_ids`).
pub(crate) fn searchable_ref_add_picker(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    placeholder: &str,
    opts: &[(String, String)],
    existing_ids: &[Value],
    width: f32,
) -> Option<String> {
    let popup_id = ui.make_persistent_id(salt);
    let search_id = popup_id.with("ref_add_q");
    let trigger_h = ui.spacing().interact_size.y;
    let btn_resp = ui.add_sized(
        egui::vec2(width, trigger_h),
        egui::Button::new(format!("{placeholder} ▾")).truncate(),
    );
    if btn_resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let mut picked: Option<String> = None;
    let popup_w = width.clamp(260.0, 420.0);
    egui::popup_below_widget(
        ui,
        popup_id,
        &btn_resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(popup_w);
            ui.set_max_width(420.0);
            let mut query: String = ui
                .ctx()
                .data_mut(|d| d.get_temp::<String>(search_id).unwrap_or_default());
            ui.horizontal(|ui| {
                let te = ui.add(
                    TextEdit::singleline(&mut query)
                        .hint_text("搜索词条 / 译文 / ID...")
                        .desired_width((popup_w - 28.0).max(140.0)),
                );
                if btn_resp.clicked() {
                    te.request_focus();
                }
                if !query.is_empty() && ui.small_button("×").clicked() {
                    query.clear();
                }
            });
            ui.ctx().data_mut(|d| d.insert_temp(search_id, query.clone()));
            ui.add_space(2.0);

            let q_trimmed = query.trim().to_lowercase();
            let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
            let candidates: Vec<usize> = opts
                .iter()
                .enumerate()
                .filter(|(_, (id, label))| {
                    let already = existing_ids
                        .iter()
                        .any(|v| v.as_str() == Some(id.as_str()));
                    if already {
                        return false;
                    }
                    q_trimmed.is_empty()
                        || contains_ci(label, &q_trimmed)
                        || contains_ci(id, &q_trimmed)
                })
                .map(|(i, _)| i)
                .collect();

            let total = candidates.len();
            ScrollArea::vertical()
                .id_salt(popup_id.with("scroll"))
                .max_height(220.0)
                .show_rows(ui, row_h, total.max(1), |ui, row_range| {
                    if total == 0 {
                        ui.weak("无可选匹配项");
                        return;
                    }
                    for row_idx in row_range {
                        if let Some(&opt_idx) = candidates.get(row_idx) {
                            if let Some((id, label)) = opts.get(opt_idx) {
                                ui.push_id(opt_idx, |ui| {
                                    if ui.selectable_label(false, label).clicked() {
                                        picked = Some(id.clone());
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                });
                            }
                        }
                    }
                });
        },
    );
    picked
}
