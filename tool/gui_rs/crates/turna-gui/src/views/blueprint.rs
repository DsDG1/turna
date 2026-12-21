//! Visual Blueprint Editor for functional lesson templates:
//! `listening`, `reading`, `dialogue`, `guide`, `mastery`, plus inline 17-type stage editing.
//!
//! Mirrors `retired-python-gui/src/widgets/lesson_blueprint.py`, `guide_editor.py`,
//! and `reading_passage_panel.py`. Uses canonical Flutter `GuideBlock` schema (`runtimeType` + `id`).

use std::collections::HashSet;
use std::path::Path;

use egui::{Color32, ComboBox, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use turna_course_core::{
    default_guide_block as core_default_guide_block, default_guide_page, CourseBundle,
    InteractionType, Lesson, MediaKind, TemplateType,
};

use crate::dialogs::pick_course_media_file;
use crate::icons::Icon;
use crate::theme::{interaction_category_color, palette};
use crate::ui_kit::{
    accent_card, clamped_field_width, clamped_width, icon_only_button, inset_panel,
    responsive_action_row, soft_badge, titled_card,
};
use crate::views::editor::{
    edit_json_str_multiline, edit_json_str_singleline, edit_json_str_with_fallback_multiline,
    edit_json_str_with_fallback_singleline, searchable_ref_add_picker, searchable_ref_picker,
    show_interaction_item_editor_indexed, truncate_preview, ResourceLookup,
};

#[derive(Default)]
pub(crate) struct DialogueStageCache {
    key: Option<(String, u64)>,
    valid_ids: HashSet<String>,
    sorted_ids: Vec<String>,
}

impl DialogueStageCache {
    pub fn clear(&mut self) {
        self.key = None;
        self.valid_ids.clear();
        self.sorted_ids.clear();
    }

    fn ensure(&mut self, lesson: &Lesson, content_rev: u64) {
        if let Some((ref lid, rev)) = self.key {
            if lid == &lesson.id && rev == content_rev {
                return;
            }
        }
        self.valid_ids.clear();
        self.sorted_ids.clear();
        if let Some(sts) = lesson.content.get("stages").and_then(Value::as_array) {
            for s in sts {
                if let Some(items) = s.get("items").and_then(Value::as_array) {
                    for it in items {
                        if let Some(id) = it.get("id").and_then(Value::as_str) {
                            if self.valid_ids.insert(id.to_string()) {
                                self.sorted_ids.push(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        self.sorted_ids.sort();
        self.key = Some((lesson.id.clone(), content_rev));
    }
}

#[derive(Default)]
pub(crate) struct BlueprintOutcome {
    pub edited: bool,
    pub structure_changed: bool,
    pub media_err: Option<String>,
}

struct BpResources<'a> {
    course_dir: Option<&'a Path>,
    lookup: ResourceLookup<'a>,
}

/// Render the visual blueprint for `lesson`.
/// Returns `(mutated, optional_media_error_toast)`.
#[allow(clippy::too_many_arguments)]
pub fn show_lesson_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    course_dir: Option<&Path>,
    add_item_type: &mut InteractionType,
    vocab_opts: &[(String, String)],
    expr_opts: &[(String, String)],
    grammar_opts: &[(String, String)],
) -> (bool, Option<String>) {
    let lookup = ResourceLookup::from_slices(vocab_opts, expr_opts, grammar_opts);
    let out = show_lesson_blueprint_tracked(ui, lesson, course_dir, add_item_type, &lookup, None);
    (out.edited || out.structure_changed, out.media_err)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_lesson_blueprint_tracked(
    ui: &mut Ui,
    lesson: &mut Lesson,
    course_dir: Option<&Path>,
    add_item_type: &mut InteractionType,
    lookup: &ResourceLookup<'_>,
    dialogue_cache: Option<(&mut DialogueStageCache, u64)>,
) -> BlueprintOutcome {
    let res = BpResources {
        course_dir,
        lookup: *lookup,
    };
    let tpl = lesson.template_type();
    let p = palette(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        let [r, g, b] = tpl.badge_rgb();
        let tpl_col = Color32::from_rgb(r, g, b);
        soft_badge(ui, &format!("{} 蓝图", tpl.label()), tpl_col);
        ui.label(
            RichText::new("可视化编排阶段、段落、规范导览块、轮次与全 17 题型完整题卡编辑。")
                .small()
                .color(p.text_muted),
        );
    });
    ui.add_space(4.0);

    let mut media_err: Option<String> = None;
    let (edited, structure_changed) = ScrollArea::vertical()
        .id_salt("blueprint_scroll")
        .show(ui, |ui| match tpl {
            TemplateType::Listening => {
                show_listening_blueprint(ui, lesson, &res, add_item_type, &mut media_err)
            }
            TemplateType::Reading => {
                show_reading_blueprint(ui, lesson, &res, add_item_type, &mut media_err)
            }
            TemplateType::Dialogue => show_dialogue_blueprint(
                ui,
                lesson,
                &res,
                add_item_type,
                &mut media_err,
                dialogue_cache,
            ),
            TemplateType::Guide => show_guide_blueprint(ui, lesson, &res),
            _ => show_stages_overview_blueprint(ui, lesson, &res, add_item_type, &mut media_err),
        })
        .inner;
    BlueprintOutcome {
        edited,
        structure_changed,
        media_err,
    }
}

fn show_listening_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> (bool, bool) {
    let course_dir = res.course_dir;
    let mut edited = false;
    let mut structure_changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("听力阶段流程 (listeningPhases)").strong());
        if ui.button("+ 新增听力阶段").clicked() {
            let entry = lesson
                .content
                .entry("listeningPhases".to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = entry.as_array_mut() {
                arr.push(json!({
                    "id": CourseBundle::next_short_id("lp"),
                    "name": format!("阶段 {}", arr.len() + 1),
                    "type": "dialogue",
                    "audioAsset": "",
                    "transcript": "",
                    "items": []
                }));
                edited = true;
                structure_changed = true;
            }
        }
    });
    ui.add_space(6.0);

    let Some(phases) = lesson
        .content
        .get_mut("listeningPhases")
        .and_then(Value::as_array_mut)
    else {
        ui.weak("暂无 listeningPhases，点击上方「+ 新增听力阶段」或套用听力预设。");
        return (edited, structure_changed);
    };

    let len = phases.len();
    let mut swap_pair: Option<(usize, usize)> = None;
    let mut remove_idx: Option<usize> = None;

    let p = palette(ui.ctx());
    for (idx, phase) in phases.iter_mut().enumerate() {
        accent_card(ui, p.domain_copilot, |ui| {
            {
                let pid = phase.get("id").and_then(Value::as_str).unwrap_or("");
                let item_count = phase
                    .get("items")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                responsive_action_row(
                    ui,
                    360.0,
                    |ui| {
                        soft_badge(
                            ui,
                            &format!("#{} · {item_count} 题", idx + 1),
                            p.domain_copilot,
                        );
                        ui.monospace(pid);
                    },
                    |ui| {
                        if icon_only_button(ui, Icon::Trash, 14.0, false)
                            .on_hover_text("删除此阶段")
                            .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                        if idx + 1 < len
                            && icon_only_button(ui, Icon::ChevronDown, 14.0, false)
                                .on_hover_text("下移")
                                .clicked()
                        {
                            swap_pair = Some((idx, idx + 1));
                        }
                        if idx > 0
                            && icon_only_button(ui, Icon::ChevronUp, 14.0, false)
                                .on_hover_text("上移")
                                .clicked()
                        {
                            swap_pair = Some((idx - 1, idx));
                        }
                    },
                );
            }

            if let Some(obj) = phase.as_object_mut() {
                ui.horizontal_wrapped(|ui| {
                    ui.label("名称:");
                    let nw = clamped_width(ui, 180.0, 100.0);
                    if edit_json_str_with_fallback_singleline(
                        ui, obj, "name", "title", nw, None, false, false,
                    ) {
                        edited = true;
                    }

                    ui.label("阶段类型:");
                    let cur_type = obj.get("type").and_then(Value::as_str).unwrap_or("dialogue");
                    let mut next_type: Option<&'static str> = None;
                    ComboBox::from_id_salt(("lp_type", idx))
                        .selected_text(cur_type)
                        .show_ui(ui, |ui| {
                            // Canonical 3 Flutter listening phase types
                            for (t, desc) in [
                                ("wordPairing", "wordPairing（词汇配对预热）"),
                                ("dialogue", "dialogue（情景听力对话）"),
                                ("summary", "summary（全文回听总结）"),
                            ] {
                                if ui.selectable_label(cur_type == t, desc).clicked() {
                                    next_type = Some(t);
                                }
                            }
                        });
                    if let Some(t) = next_type {
                        obj.insert("type".to_string(), Value::String(t.to_string()));
                        if t == "summary" && obj.remove("items").is_some() {
                            structure_changed = true;
                        }
                        edited = true;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("音频路径 (audioAsset):");
                    if edit_json_str_singleline(ui, obj, "audioAsset", 240.0, None, false) {
                        edited = true;
                    }
                    if ui
                        .small_button("选音频")
                        .on_hover_text("选择本地音频并安全拷入 media/audio/")
                        .clicked()
                    {
                        match pick_course_media_file(course_dir, MediaKind::Audio, Some("audio")) {
                            Ok(Some(rel)) => {
                                obj.insert("audioAsset".to_string(), Value::String(rel));
                                edited = true;
                            }
                            Ok(None) => {}
                            Err(e) => *media_err = Some(format!("音频导入失败: {e}")),
                        }
                    }
                    if obj
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .is_empty()
                    {
                        ui.colored_label(p.warn, "缺音频");
                    }
                });

                ui.label("原文文本 (transcript):");
                if edit_json_str_multiline(
                    ui,
                    obj,
                    "transcript",
                    2,
                    f32::INFINITY,
                    None,
                    false,
                    false,
                ) {
                    edited = true;
                }

                let active_type = obj.get("type").and_then(Value::as_str).unwrap_or("dialogue");
                if active_type == "summary" {
                    ui.weak("ℹ summary（全文回听总结）阶段按规范不含互动题目。");
                } else {
                    let (ie, isc) = show_inline_items_editor(
                        ui,
                        obj,
                        format!("lp_{idx}"),
                        add_item_type,
                        res,
                        media_err,
                    );
                    edited |= ie;
                    structure_changed |= isc;
                }
            }
        });
        ui.add_space(6.0);
    }

    if let Some((a, b)) = swap_pair {
        phases.swap(a, b);
        edited = true;
    } else if let Some(idx) = remove_idx {
        phases.remove(idx);
        edited = true;
        structure_changed = true;
    }
    (edited, structure_changed)
}

fn show_reading_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> (bool, bool) {
    let course_dir = res.course_dir;
    let mut edited = false;
    let mut structure_changed = false;

    if !lesson.content.contains_key("readingPassage") {
        lesson.content.insert(
            "readingPassage".to_string(),
            json!({
                "title": "",
                "paragraphs": [],
                "difficulty": 1
            }),
        );
    }

    let p = palette(ui.ctx());
    if let Some(obj) = lesson
        .content
        .get_mut("readingPassage")
        .and_then(Value::as_object_mut)
    {
        titled_card(
            ui,
            p.domain_overview,
            "阅读篇章 (readingPassage)",
            None,
            |_| {},
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("标题:");
                    let tw = clamped_width(ui, 260.0, 120.0);
                    if edit_json_str_singleline(ui, obj, "title", tw, None, false) {
                        edited = true;
                    }

                    ui.label("难度 (1-5):");
                    let mut diff =
                        obj.get("difficulty").and_then(Value::as_i64).unwrap_or(1) as i32;
                    if ui.add(egui::DragValue::new(&mut diff).range(1..=5)).changed() {
                        obj.insert("difficulty".to_string(), json!(diff));
                        edited = true;
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label("插图 (imageAsset):");
                    let iw = clamped_width(ui, 220.0, 110.0);
                    if edit_json_str_singleline(ui, obj, "imageAsset", iw, None, true) {
                        edited = true;
                    }
                    if ui.small_button("选图").clicked() {
                        match pick_course_media_file(course_dir, MediaKind::Image, Some("images")) {
                            Ok(Some(rel)) => {
                                obj.insert("imageAsset".to_string(), Value::String(rel));
                                edited = true;
                            }
                            Ok(None) => {}
                            Err(e) => *media_err = Some(format!("图片导入失败: {e}")),
                        }
                    }
                    ui.label("图注 (imageAlt):");
                    let aw = clamped_width(ui, 180.0, 100.0);
                    if edit_json_str_singleline(ui, obj, "imageAlt", aw, None, true) {
                        edited = true;
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label("关联词 ID:");
                    let mut rm_w: Option<usize> = None;
                    let add_w: Option<String>;
                    {
                        let existing = obj
                            .get("linkedWordIds")
                            .and_then(Value::as_array)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        for (wi, val) in existing.iter().enumerate() {
                            if let Some(wid) = val.as_str() {
                                let lbl = res.lookup.lookup_vocab(wid, wid);
                                if ui.small_button(format!("{lbl} ×")).clicked() {
                                    rm_w = Some(wi);
                                }
                            }
                        }
                        add_w = searchable_ref_add_picker(
                            ui,
                            "reading_add_linked_word",
                            "+ 选关联词...",
                            res.lookup.vocab_opts,
                            existing,
                            180.0,
                        );
                    }
                    if let Some(i) = rm_w {
                        let remove_key = if let Some(arr) =
                            obj.get_mut("linkedWordIds").and_then(Value::as_array_mut)
                        {
                            if i < arr.len() {
                                arr.remove(i);
                            }
                            arr.is_empty()
                        } else {
                            false
                        };
                        if remove_key {
                            obj.remove("linkedWordIds");
                        }
                        edited = true;
                    }
                    if let Some(new_id) = add_w {
                        let arr = obj
                            .entry("linkedWordIds".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Some(vec) = arr.as_array_mut() {
                            if !vec.iter().any(|v| v.as_str() == Some(new_id.as_str())) {
                                vec.push(Value::String(new_id));
                                edited = true;
                            }
                        }
                    }

                    ui.separator();
                    ui.label("关联表达 ID:");
                    let mut rm_e: Option<usize> = None;
                    let add_e: Option<String>;
                    {
                        let existing = obj
                            .get("linkedExpressionIds")
                            .and_then(Value::as_array)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        for (ei, val) in existing.iter().enumerate() {
                            if let Some(eid) = val.as_str() {
                                let lbl = res.lookup.lookup_expr(eid, eid);
                                if ui.small_button(format!("{lbl} ×")).clicked() {
                                    rm_e = Some(ei);
                                }
                            }
                        }
                        add_e = searchable_ref_add_picker(
                            ui,
                            "reading_add_linked_expr",
                            "+ 选关联表达...",
                            res.lookup.expr_opts,
                            existing,
                            180.0,
                        );
                    }
                    if let Some(i) = rm_e {
                        let remove_key = if let Some(arr) =
                            obj.get_mut("linkedExpressionIds").and_then(Value::as_array_mut)
                        {
                            if i < arr.len() {
                                arr.remove(i);
                            }
                            arr.is_empty()
                        } else {
                            false
                        };
                        if remove_key {
                            obj.remove("linkedExpressionIds");
                        }
                        edited = true;
                    }
                    if let Some(new_id) = add_e {
                        let arr = obj
                            .entry("linkedExpressionIds".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Some(vec) = arr.as_array_mut() {
                            if !vec.iter().any(|v| v.as_str() == Some(new_id.as_str())) {
                                vec.push(Value::String(new_id));
                                edited = true;
                            }
                        }
                    }
                });

                egui::CollapsingHeader::new("词形映射表 (wordFormMap)")
                    .id_salt("reading_word_form_map")
                    .default_open(false)
                    .show(ui, |ui| {
                        let mut pairs: Vec<(String, String)> = obj
                            .get("wordFormMap")
                            .and_then(Value::as_object)
                            .map(|m| {
                                m.iter()
                                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut map_changed = false;
                        let mut rm_pair = None;
                        for (idx, (surf, wid)) in pairs.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label("表层词形:");
                                if ui
                                    .add(TextEdit::singleline(surf).desired_width(140.0))
                                    .changed()
                                {
                                    map_changed = true;
                                }
                                ui.label("→ 词条:");
                                let w_lbl = res.lookup.lookup_vocab(wid, "(选择词条)");
                                if let Some(picked) = searchable_ref_picker(
                                    ui,
                                    ("wfm_word", idx),
                                    wid,
                                    w_lbl,
                                    res.lookup.vocab_opts,
                                    200.0,
                                    false,
                                ) {
                                    if picked != *wid {
                                        *wid = picked;
                                        map_changed = true;
                                    }
                                }
                                if ui.small_button("删").clicked() {
                                    rm_pair = Some(idx);
                                }
                            });
                        }
                        if let Some(i) = rm_pair {
                            pairs.remove(i);
                            map_changed = true;
                        }
                        if ui.small_button("+ 新增词形映射").clicked() {
                            let first_wid = res
                                .lookup
                                .vocab_opts
                                .first()
                                .map(|(id, _)| id.clone())
                                .unwrap_or_else(|| "w-ev".to_string());
                            pairs.push(("evde".to_string(), first_wid));
                            map_changed = true;
                        }
                        if map_changed {
                            let mut m = serde_json::Map::new();
                            for (k, v) in pairs {
                                let kt = k.trim();
                                if !kt.is_empty() {
                                    m.insert(kt.to_string(), Value::String(v.trim().to_string()));
                                }
                            }
                            if m.is_empty() {
                                obj.remove("wordFormMap");
                            } else {
                                obj.insert("wordFormMap".to_string(), Value::Object(m));
                            }
                            edited = true;
                        }
                    });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("正文段落").strong());
                    if ui.small_button("+ 新增段落").clicked() {
                        let paras = obj
                            .entry("paragraphs".to_string())
                            .or_insert_with(|| json!([]));
                        if let Some(arr) = paras.as_array_mut() {
                            arr.push(Value::String(String::new()));
                            edited = true;
                            structure_changed = true;
                        }
                    }
                });

                if let Some(arr) = obj.get_mut("paragraphs").and_then(Value::as_array_mut) {
                    let len = arr.len();
                    let mut swap_pair: Option<(usize, usize)> = None;
                    let mut remove_idx: Option<usize> = None;

                    for (idx, para) in arr.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("P{}", idx + 1));
                            let para_w = (ui.available_width() - 62.0).max(100.0);
                            match para {
                                Value::String(text) => {
                                    if ui
                                        .add(
                                            TextEdit::multiline(text)
                                                .desired_rows(2)
                                                .desired_width(para_w),
                                        )
                                        .changed()
                                    {
                                        edited = true;
                                    }
                                }
                                _ => {
                                    let mut text = para.as_str().unwrap_or("").to_string();
                                    if ui
                                        .add(
                                            TextEdit::multiline(&mut text)
                                                .desired_rows(2)
                                                .desired_width(para_w),
                                        )
                                        .changed()
                                    {
                                        *para = Value::String(text);
                                        edited = true;
                                    }
                                }
                            }
                            ui.vertical(|ui| {
                                if idx > 0
                                    && icon_only_button(ui, Icon::ChevronUp, 13.0, false)
                                        .on_hover_text("上移")
                                        .clicked()
                                {
                                    swap_pair = Some((idx - 1, idx));
                                }
                                if idx + 1 < len
                                    && icon_only_button(ui, Icon::ChevronDown, 13.0, false)
                                        .on_hover_text("下移")
                                        .clicked()
                                {
                                    swap_pair = Some((idx, idx + 1));
                                }
                                if icon_only_button(ui, Icon::Trash, 13.0, false)
                                    .on_hover_text("删除段落")
                                    .clicked()
                                {
                                    remove_idx = Some(idx);
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }

                    if let Some((a, b)) = swap_pair {
                        arr.swap(a, b);
                        edited = true;
                    } else if let Some(idx) = remove_idx {
                        arr.remove(idx);
                        edited = true;
                        structure_changed = true;
                    }
                }
            },
        );
    }

    ui.add_space(8.0);
    let (se, ssc) = show_stages_overview_blueprint(ui, lesson, res, add_item_type, media_err);
    edited |= se;
    structure_changed |= ssc;
    (edited, structure_changed)
}

fn show_dialogue_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
    mut dialogue_cache: Option<(&mut DialogueStageCache, u64)>,
) -> (bool, bool) {
    let course_dir = res.course_dir;
    let mut edited = false;
    let mut structure_changed = false;

    // Cache dialogue stage interaction IDs keyed by `(lesson.id, content_revision)`!
    let mut add_linked_item_for_turn: Option<String> = None;
    {
        if let Some((cache, content_rev)) = dialogue_cache.as_mut() {
            cache.ensure(lesson, *content_rev);
        }
        let mut local_cache = DialogueStageCache::default();
        let active_cache: &DialogueStageCache = match dialogue_cache.as_ref() {
            Some((cache, _)) => cache,
            None => {
                local_cache.ensure(lesson, 0);
                &local_cache
            }
        };
        let valid_item_ids = &active_cache.valid_ids;
        let sorted_ids = active_cache.sorted_ids.as_slice();

        if !lesson.content.contains_key("dialogueScene") {
            lesson.content.insert(
                "dialogueScene".to_string(),
                json!({
                    "id": CourseBundle::next_short_id("scene"),
                    "title": "",
                    "characters": [],
                    "turns": []
                }),
            );
        }

        let p = palette(ui.ctx());
        if let Some(obj) = lesson
            .content
            .get_mut("dialogueScene")
            .and_then(Value::as_object_mut)
        {
            titled_card(
                ui,
                p.domain_teacher,
                "情景对话场景 (dialogueScene)",
                None,
                |_| {},
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("场景标题:");
                        let tw = clamped_width(ui, 260.0, 120.0);
                        if edit_json_str_singleline(ui, obj, "title", tw, None, false) {
                            edited = true;
                        }
                    });

                    // Characters (with imageAsset avatar picker)
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("角色列表").strong());
                        if ui.small_button("+ 新增角色").clicked() {
                            let chars = obj
                                .entry("characters".to_string())
                                .or_insert_with(|| json!([]));
                            if let Some(arr) = chars.as_array_mut() {
                                arr.push(json!({
                                    "id": format!("char{}", arr.len() + 1),
                                    "name": format!("角色 {}", arr.len() + 1),
                                    "imageAsset": ""
                                }));
                                edited = true;
                            }
                        }
                    });
                    let mut char_ids: Vec<String> = Vec::new();
                    if let Some(chars) = obj.get_mut("characters").and_then(Value::as_array_mut) {
                        let mut rm_char = None;
                        for (i, ch) in chars.iter_mut().enumerate() {
                            if let Some(co) = ch.as_object_mut() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("ID:");
                                    if edit_json_str_singleline(ui, co, "id", 80.0, None, false) {
                                        edited = true;
                                    }
                                    if let Some(cid) = co.get("id").and_then(Value::as_str) {
                                        char_ids.push(cid.to_string());
                                    } else {
                                        char_ids.push(String::new());
                                    }
                                    ui.label("名:");
                                    if edit_json_str_singleline(ui, co, "name", 100.0, None, false)
                                    {
                                        edited = true;
                                    }
                                    ui.label("头像:");
                                    let iw = clamped_width(ui, 140.0, 90.0);
                                    if edit_json_str_singleline(
                                        ui,
                                        co,
                                        "imageAsset",
                                        iw,
                                        Some("media/images/..."),
                                        true,
                                    ) {
                                        edited = true;
                                    }
                                    if ui.small_button("选图").clicked() {
                                        match pick_course_media_file(
                                            course_dir,
                                            MediaKind::Image,
                                            Some("images"),
                                        ) {
                                            Ok(Some(rel)) => {
                                                co.insert(
                                                    "imageAsset".to_string(),
                                                    Value::String(rel),
                                                );
                                                edited = true;
                                            }
                                            Ok(None) => {}
                                            Err(e) => {
                                                *media_err = Some(format!("头像导入失败: {e}"));
                                            }
                                        }
                                    }
                                    if icon_only_button(ui, Icon::Trash, 13.0, false)
                                        .on_hover_text("删除角色")
                                        .clicked()
                                    {
                                        rm_char = Some(i);
                                    }
                                });
                            }
                        }
                        if let Some(i) = rm_char {
                            chars.remove(i);
                            edited = true;
                        }
                    }

                    // Turns (dialogue lines & interactive response turns)
                    let default_spk = char_ids.first().map(String::as_str).unwrap_or("ayse");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("对话轮次 (turns)").strong());
                        if ui.small_button("+ 新增对白轮次").clicked() {
                            let spk = default_spk.to_string();
                            let turns = obj.entry("turns".to_string()).or_insert_with(|| json!([]));
                            if let Some(arr) = turns.as_array_mut() {
                                arr.push(json!({
                                    "id": CourseBundle::next_short_id("turn"),
                                    "speakerId": spk,
                                    "text": ""
                                }));
                                edited = true;
                                structure_changed = true;
                            }
                        }
                        if ui
                            .small_button("+ 新增互动回应轮次")
                            .on_hover_text("同时在下方 stages 中新建一道关联互动题")
                            .clicked()
                        {
                            let spk = default_spk.to_string();
                            let new_item_id = CourseBundle::next_short_id("mc");
                            let turns = obj.entry("turns".to_string()).or_insert_with(|| json!([]));
                            if let Some(arr) = turns.as_array_mut() {
                                arr.push(json!({
                                    "id": CourseBundle::next_short_id("turn"),
                                    "speakerId": spk,
                                    "interactionId": new_item_id
                                }));
                                add_linked_item_for_turn = Some(new_item_id);
                                edited = true;
                                structure_changed = true;
                            }
                        }
                    });

                    if let Some(turns) = obj.get_mut("turns").and_then(Value::as_array_mut) {
                        let len = turns.len();
                        let mut swap_pair = None;
                        let mut rm_turn = None;
                        for (idx, turn) in turns.iter_mut().enumerate() {
                            if let Some(to) = turn.as_object_mut() {
                                ui.horizontal(|ui| {
                                    ui.label(format!("#{}", idx + 1));
                                    if !char_ids.is_empty() {
                                        let cur_spk = to
                                            .get("speakerId")
                                            .and_then(Value::as_str)
                                            .unwrap_or("");
                                        let mut next_spk: Option<String> = None;
                                        ComboBox::from_id_salt(("dlg_turn_spk", idx))
                                            .selected_text(if cur_spk.is_empty() {
                                                "(角色)"
                                            } else {
                                                cur_spk
                                            })
                                            .width(92.0)
                                            .show_ui(ui, |ui| {
                                                for cid in &char_ids {
                                                    if ui
                                                        .selectable_label(cur_spk == cid, cid)
                                                        .clicked()
                                                    {
                                                        next_spk = Some(cid.clone());
                                                    }
                                                }
                                            });
                                        let effective_spk = next_spk.as_deref().unwrap_or(cur_spk);
                                        let unknown_spk = !effective_spk.is_empty()
                                            && !char_ids.iter().any(|c| c == effective_spk);
                                        let spk_changed =
                                            next_spk.as_deref().is_some_and(|ns| ns != cur_spk);
                                        if spk_changed {
                                            if let Some(ns) = next_spk {
                                                to.insert(
                                                    "speakerId".to_string(),
                                                    Value::String(ns),
                                                );
                                                edited = true;
                                            }
                                        }
                                        if unknown_spk {
                                            ui.colored_label(p.warn, "未定义角色");
                                        }
                                    } else if edit_json_str_singleline(
                                        ui,
                                        to,
                                        "speakerId",
                                        80.0,
                                        None,
                                        false,
                                    ) {
                                        edited = true;
                                    }

                                    let has_iid =
                                        to.get("interactionId").is_some_and(Value::is_string);
                                    if has_iid {
                                        let cur_iid = to
                                            .get("interactionId")
                                            .and_then(Value::as_str)
                                            .unwrap_or("");
                                        let mut next_iid: Option<String> = None;
                                        ui.colored_label(p.accent_text, "关联互动题:");
                                        ComboBox::from_id_salt(("dlg_turn_iid", idx))
                                            .selected_text(cur_iid)
                                            .width(clamped_width(ui, 135.0, 90.0))
                                            .show_ui(ui, |ui| {
                                                for cand in sorted_ids {
                                                    if ui
                                                        .selectable_label(cur_iid == cand, cand)
                                                        .clicked()
                                                    {
                                                        next_iid = Some(cand.clone());
                                                    }
                                                }
                                            });
                                        let effective_iid = next_iid.as_deref().unwrap_or(cur_iid);
                                        let dangling = !valid_item_ids.contains(effective_iid);
                                        let iid_changed =
                                            next_iid.as_deref().is_some_and(|ni| ni != cur_iid);
                                        if iid_changed {
                                            if let Some(ni) = next_iid {
                                                to.insert(
                                                    "interactionId".to_string(),
                                                    Value::String(ni),
                                                );
                                                edited = true;
                                            }
                                        }
                                        if dangling {
                                            ui.colored_label(p.danger, "悬空引用");
                                        }
                                    } else {
                                        let tw = clamped_field_width(ui, 260.0, 96.0);
                                        if edit_json_str_singleline(
                                            ui, to, "text", tw, None, false,
                                        ) {
                                            edited = true;
                                        }
                                    }
                                    if idx > 0 && ui.small_button("↑").clicked() {
                                        swap_pair = Some((idx - 1, idx));
                                    }
                                    if idx + 1 < len && ui.small_button("↓").clicked() {
                                        swap_pair = Some((idx, idx + 1));
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_turn = Some(idx);
                                    }
                                });
                            }
                        }
                        if let Some((a, b)) = swap_pair {
                            turns.swap(a, b);
                            edited = true;
                        } else if let Some(i) = rm_turn {
                            turns.remove(i);
                            edited = true;
                            structure_changed = true;
                        }
                    }
                },
            );
        }
    }

    if let Some(item_id) = add_linked_item_for_turn {
        if let Some((cache, _)) = dialogue_cache {
            cache.clear();
        }
        let mut item = InteractionType::MultipleChoice.default_item_json();
        if let Some(io) = item.as_object_mut() {
            io.insert("id".to_string(), Value::String(item_id));
        }
        let stages = lesson.content.entry("stages".to_string()).or_insert_with(|| {
            json!([{
                "id": CourseBundle::next_short_id("st"),
                "name": "对话互动",
                "items": []
            }])
        });
        if let Some(arr) = stages.as_array_mut() {
            if arr.is_empty() {
                arr.push(json!({
                    "id": CourseBundle::next_short_id("st"),
                    "name": "对话互动",
                    "items": []
                }));
            }
            if let Some(items) = arr[0]
                .as_object_mut()
                .map(|o| o.entry("items".to_string()).or_insert_with(|| json!([])))
                .and_then(Value::as_array_mut)
            {
                items.push(item);
            }
        }
        structure_changed = true;
    }

    ui.add_space(8.0);
    let (se, ssc) = show_stages_overview_blueprint(ui, lesson, res, add_item_type, media_err);
    edited |= se;
    structure_changed |= ssc;

    (edited, structure_changed)
}

fn ensure_block_canonical(map: &mut serde_json::Map<String, Value>, btype: &str) {
    map.remove("type");
    if map.get("runtimeType").and_then(Value::as_str) != Some(btype) {
        map.insert("runtimeType".to_string(), Value::String(btype.to_string()));
    }
    if map
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty())
    {
        map.insert(
            "id".to_string(),
            Value::String(CourseBundle::next_short_id("gb")),
        );
    }
}

fn show_guide_blueprint(ui: &mut Ui, lesson: &mut Lesson, res: &BpResources<'_>) -> (bool, bool) {
    let mut edited = false;
    let mut structure_changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("导览分页 (pages · Flutter 规范 Schema)").strong());
        if ui.button("+ 新增分页").clicked() {
            let pages = lesson
                .content
                .entry("pages".to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = pages.as_array_mut() {
                arr.push(default_guide_page(&format!("第 {} 页", arr.len() + 1)));
                edited = true;
                structure_changed = true;
            }
        }
    });
    ui.add_space(6.0);

    let Some(pages) = lesson.content.get_mut("pages").and_then(Value::as_array_mut) else {
        ui.weak("暂无分页，点击「+ 新增分页」开始编辑导览内容。");
        return (edited, structure_changed);
    };

    let len = pages.len();
    let mut swap_pair = None;
    let mut rm_idx = None;

    let p = palette(ui.ctx());
    for (idx, page) in pages.iter_mut().enumerate() {
        if let Some(obj) = page.as_object_mut() {
            accent_card(ui, p.domain_workshop, |ui| {
                responsive_action_row(
                    ui,
                    400.0,
                    |ui| {
                        soft_badge(ui, &format!("Page {}", idx + 1), p.domain_workshop);
                        let tw = clamped_field_width(ui, 240.0, 96.0);
                        if edit_json_str_singleline(ui, obj, "title", tw, None, false) {
                            edited = true;
                        }
                    },
                    |ui| {
                        if icon_only_button(ui, Icon::Trash, 14.0, false)
                            .on_hover_text("删除分页")
                            .clicked()
                        {
                            rm_idx = Some(idx);
                        }
                        if idx + 1 < len
                            && icon_only_button(ui, Icon::ChevronDown, 14.0, false)
                                .on_hover_text("下移")
                                .clicked()
                        {
                            swap_pair = Some((idx, idx + 1));
                        }
                        if idx > 0
                            && icon_only_button(ui, Icon::ChevronUp, 14.0, false)
                                .on_hover_text("上移")
                                .clicked()
                        {
                            swap_pair = Some((idx - 1, idx));
                        }
                    },
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("眉标 (kicker):");
                    let kw = clamped_width(ui, 180.0, 100.0);
                    if edit_json_str_singleline(ui, obj, "kicker", kw, None, false) {
                        edited = true;
                    }
                    ui.label("下一页文案 (nextLabel):");
                    let nlw = clamped_width(ui, 130.0, 90.0);
                    if edit_json_str_with_fallback_singleline(
                        ui,
                        obj,
                        "nextLabel",
                        "ctaLabel",
                        nlw,
                        None,
                        true,
                        false,
                    ) {
                        edited = true;
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("跳转课时 (nextLessonId):");
                    let w1 = clamped_width(ui, 140.0, 90.0);
                    if edit_json_str_singleline(ui, obj, "nextLessonId", w1, None, true) {
                        edited = true;
                    }
                    ui.label("子课 ID (nextSubLessonId):");
                    let w2 = clamped_width(ui, 140.0, 90.0);
                    if edit_json_str_singleline(ui, obj, "nextSubLessonId", w2, None, true) {
                        edited = true;
                    }
                });

                if edit_json_str_with_fallback_multiline(
                    ui,
                    obj,
                    "intro",
                    "body",
                    2,
                    f32::INFINITY,
                    Some("本页导语 (intro)..."),
                    false,
                    false,
                ) {
                    edited = true;
                }

                ui.add_space(4.0);
                if show_guide_blocks_editor(ui, obj, idx, res) {
                    edited = true;
                }
            });
            ui.add_space(6.0);
        }
    }

    if let Some((a, b)) = swap_pair {
        pages.swap(a, b);
        edited = true;
    } else if let Some(i) = rm_idx {
        pages.remove(i);
        edited = true;
        structure_changed = true;
    }

    (edited, structure_changed)
}

fn show_guide_blocks_editor(
    ui: &mut Ui,
    page_obj: &mut serde_json::Map<String, Value>,
    page_idx: usize,
    res: &BpResources<'_>,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("导览内容块 (blocks · runtimeType):").small().strong());
        for (kind, label) in [
            ("text", "+文本"),
            ("terms", "+术语表"),
            ("classification", "+分类卡片"),
            ("suffixBuilder", "+词缀构造"),
            ("wordOrder", "+语序"),
        ] {
            if ui.small_button(label).clicked() {
                let blocks = page_obj
                    .entry("blocks".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(arr) = blocks.as_array_mut() {
                    arr.push(core_default_guide_block(kind));
                    changed = true;
                }
            }
        }
    });

    let Some(blocks) = page_obj.get_mut("blocks").and_then(Value::as_array_mut) else {
        return changed;
    };
    let len = blocks.len();
    let mut swap_pair = None;
    let mut rm_idx = None;

    let p = palette(ui.ctx());
    for (b_idx, block) in blocks.iter_mut().enumerate() {
        let Some(bo) = block.as_object_mut() else {
            continue;
        };
        let btype = bo
            .get("runtimeType")
            .or_else(|| bo.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("text")
            .to_string();
        let block_accent = match btype.as_str() {
            "text" => p.domain_editor,
            "terms" => p.domain_resources,
            "classification" => p.domain_overview,
            "suffixBuilder" => p.domain_workshop,
            "wordOrder" => p.domain_teacher,
            _ => p.accent_text,
        };

        inset_panel(ui, |ui| {
            {
                let bid = bo.get("id").and_then(Value::as_str).unwrap_or("");
                responsive_action_row(
                    ui,
                    340.0,
                    |ui| {
                        soft_badge(ui, &format!("Block #{} · {btype}", b_idx + 1), block_accent);
                        if !bid.is_empty() {
                            ui.monospace(bid);
                        }
                    },
                    |ui| {
                        if icon_only_button(ui, Icon::Trash, 14.0, false)
                            .on_hover_text("删除块")
                            .clicked()
                        {
                            rm_idx = Some(b_idx);
                        }
                        if b_idx + 1 < len
                            && icon_only_button(ui, Icon::ChevronDown, 14.0, false)
                                .on_hover_text("下移")
                                .clicked()
                        {
                            swap_pair = Some((b_idx, b_idx + 1));
                        }
                        if b_idx > 0
                            && icon_only_button(ui, Icon::ChevronUp, 14.0, false)
                                .on_hover_text("上移")
                                .clicked()
                        {
                            swap_pair = Some((b_idx - 1, b_idx));
                        }
                    },
                );
            }

            match btype.as_str() {
                "text" => {
                    ui.horizontal(|ui| {
                        ui.label("标题 (title):");
                        if edit_json_str_with_fallback_singleline(
                            ui, bo, "title", "heading", 240.0, None, false, true,
                        ) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                    });
                    if edit_json_str_with_fallback_multiline(
                        ui,
                        bo,
                        "body",
                        "text",
                        2,
                        f32::INFINITY,
                        Some("正文 (body)..."),
                        false,
                        true,
                    ) {
                        ensure_block_canonical(bo, &btype);
                        changed = true;
                    }
                }
                "terms" => {
                    let mut compact = bo.get("compact").and_then(Value::as_bool).unwrap_or(false);
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if edit_json_str_singleline(ui, bo, "title", 180.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        if ui.checkbox(&mut compact, "紧凑模式 (compact)").changed() {
                            ensure_block_canonical(bo, &btype);
                            bo.insert("compact".to_string(), Value::Bool(compact));
                            changed = true;
                        }
                        if ui.small_button("+ 词条").clicked() {
                            ensure_block_canonical(bo, &btype);
                            let arr = bo.entry("items".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({ "text": "", "translation": "", "note": "" }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(items) = bo.get_mut("items").and_then(Value::as_array_mut) {
                        let mut rm = None;
                        for (i, it) in items.iter_mut().enumerate() {
                            if let Some(io) = it.as_object_mut() {
                                ui.horizontal(|ui| {
                                    if edit_json_str_with_fallback_singleline(
                                        ui,
                                        io,
                                        "text",
                                        "term",
                                        100.0,
                                        Some("词形"),
                                        false,
                                        true,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_with_fallback_singleline(
                                        ui,
                                        io,
                                        "translation",
                                        "meaning",
                                        110.0,
                                        Some("翻译"),
                                        false,
                                        true,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        io,
                                        "note",
                                        100.0,
                                        Some("备注"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        io,
                                        "speechText",
                                        95.0,
                                        Some("朗读文本"),
                                        true,
                                    ) {
                                        changed = true;
                                    }
                                    let cur_wid = io
                                        .get("wordId")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let display_wid = if cur_wid.is_empty() {
                                        "(关联词)"
                                    } else {
                                        cur_wid
                                    };
                                    if let Some(picked) = searchable_ref_picker(
                                        ui,
                                        ("gb_term_wid", page_idx, b_idx, i),
                                        cur_wid,
                                        display_wid,
                                        res.lookup.vocab_opts,
                                        105.0,
                                        true,
                                    ) {
                                        if picked != cur_wid {
                                            if picked.is_empty() {
                                                io.remove("wordId");
                                            } else {
                                                io.insert(
                                                    "wordId".to_string(),
                                                    Value::String(picked),
                                                );
                                            }
                                            changed = true;
                                        }
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm = Some(i);
                                    }
                                });
                            }
                        }
                        if let Some(i) = rm {
                            items.remove(i);
                            changed = true;
                        }
                    }
                }
                "classification" => {
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if edit_json_str_singleline(ui, bo, "title", 140.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        ui.label("说明:");
                        if edit_json_str_with_fallback_singleline(
                            ui,
                            bo,
                            "instruction",
                            "prompt",
                            220.0,
                            None,
                            false,
                            true,
                        ) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.strong("分类桶 (categories):");
                        if ui.small_button("+ 分类桶").clicked() {
                            ensure_block_canonical(bo, &btype);
                            let arr = bo
                                .entry("categories".to_string())
                                .or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({
                                    "id": CourseBundle::next_short_id("gc"),
                                    "label": "新分类",
                                    "description": ""
                                }));
                                changed = true;
                            }
                        }
                    });
                    let mut cat_opts: Vec<(String, String)> = Vec::new();
                    if let Some(cats) = bo.get_mut("categories").and_then(Value::as_array_mut) {
                        let mut rm_cat = None;
                        for (i, c) in cats.iter_mut().enumerate() {
                            if let Some(co) = c.as_object_mut() {
                                ui.horizontal(|ui| {
                                    let cid_str = co
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    ui.monospace(cid_str);
                                    if edit_json_str_singleline(
                                        ui,
                                        co,
                                        "label",
                                        110.0,
                                        Some("label"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        co,
                                        "description",
                                        160.0,
                                        Some("description"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_cat = Some(i);
                                    }
                                });
                                let cid = co
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                let clbl = co
                                    .get("label")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                cat_opts.push((cid, clbl));
                            }
                        }
                        if let Some(i) = rm_cat {
                            cats.remove(i);
                            changed = true;
                        }
                    }

                    ui.horizontal(|ui| {
                        ui.strong("待分类卡片 (cards):");
                        if ui.small_button("+ 卡片").clicked() {
                            ensure_block_canonical(bo, &btype);
                            let default_cid =
                                cat_opts.first().map(|(id, _)| id.clone()).unwrap_or_default();
                            let arr = bo.entry("cards".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({
                                    "id": CourseBundle::next_short_id("gcard"),
                                    "text": "",
                                    "categoryId": default_cid,
                                    "hint": "",
                                    "highlight": ""
                                }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(cards) = bo.get_mut("cards").and_then(Value::as_array_mut) {
                        let mut rm_card = None;
                        for (i, card) in cards.iter_mut().enumerate() {
                            if let Some(co) = card.as_object_mut() {
                                ui.horizontal(|ui| {
                                    if edit_json_str_singleline(
                                        ui,
                                        co,
                                        "text",
                                        105.0,
                                        Some("词/句"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    let cur_cid = co
                                        .get("categoryId")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let cur_lbl = cat_opts
                                        .iter()
                                        .find(|(id, _)| id == cur_cid)
                                        .map(|(_, l)| l.as_str())
                                        .unwrap_or(if cur_cid.is_empty() {
                                            "(选分类)"
                                        } else {
                                            cur_cid
                                        });
                                    let mut next_cid: Option<String> = None;
                                    ComboBox::from_id_salt(("gb_cls", page_idx, b_idx, i))
                                        .selected_text(cur_lbl)
                                        .width(105.0)
                                        .show_ui(ui, |ui| {
                                            for (opt_id, opt_lbl) in &cat_opts {
                                                if ui
                                                    .selectable_label(cur_cid == opt_id, opt_lbl)
                                                    .clicked()
                                                {
                                                    next_cid = Some(opt_id.clone());
                                                }
                                            }
                                        });
                                    if let Some(nc) = next_cid {
                                        if nc != cur_cid {
                                            co.insert("categoryId".to_string(), Value::String(nc));
                                            changed = true;
                                        }
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        co,
                                        "highlight",
                                        65.0,
                                        Some("高亮字母"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        co,
                                        "hint",
                                        110.0,
                                        Some("提示 (hint)"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_card = Some(i);
                                    }
                                });
                            }
                        }
                        if let Some(i) = rm_card {
                            cards.remove(i);
                            changed = true;
                        }
                    }

                    ui.horizontal(|ui| {
                        ui.label("完成寄语 (completionNote):");
                        if edit_json_str_singleline(ui, bo, "completionNote", 260.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                    });
                }
                "suffixBuilder" => {
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if edit_json_str_singleline(ui, bo, "title", 140.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        ui.label("说明:");
                        if edit_json_str_singleline(ui, bo, "instruction", 200.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        if ui.small_button("+ 示例词根").clicked() {
                            ensure_block_canonical(bo, &btype);
                            let arr =
                                bo.entry("examples".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({
                                    "id": CourseBundle::next_short_id("gex"),
                                    "root": "",
                                    "rootMeaning": "",
                                    "label": "",
                                    "steps": [{ "suffix": "", "result": "", "meaning": "" }]
                                }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(examples) = bo.get_mut("examples").and_then(Value::as_array_mut) {
                        let mut rm_ex = None;
                        for (ei, ex) in examples.iter_mut().enumerate() {
                            if let Some(eo) = ex.as_object_mut() {
                                ui.horizontal(|ui| {
                                    ui.label("词根:");
                                    if edit_json_str_singleline(ui, eo, "root", 80.0, None, false) {
                                        changed = true;
                                    }
                                    ui.label("原义:");
                                    if edit_json_str_singleline(
                                        ui,
                                        eo,
                                        "rootMeaning",
                                        80.0,
                                        None,
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    ui.label("标签:");
                                    if edit_json_str_singleline(ui, eo, "label", 100.0, None, false)
                                    {
                                        changed = true;
                                    }
                                    if ui.small_button("+ 步进").clicked() {
                                        let st = eo
                                            .entry("steps".to_string())
                                            .or_insert_with(|| json!([]));
                                        if let Some(a) = st.as_array_mut() {
                                            a.push(json!({ "suffix": "", "result": "", "meaning": "" }));
                                            changed = true;
                                        }
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_ex = Some(ei);
                                    }
                                });
                                if let Some(steps) =
                                    eo.get_mut("steps").and_then(Value::as_array_mut)
                                {
                                    let mut rm_st = None;
                                    for (si, st) in steps.iter_mut().enumerate() {
                                        if let Some(so) = st.as_object_mut() {
                                            ui.horizontal(|ui| {
                                                ui.add_space(16.0);
                                                if edit_json_str_singleline(
                                                    ui,
                                                    so,
                                                    "suffix",
                                                    70.0,
                                                    Some("suffix"),
                                                    false,
                                                ) {
                                                    changed = true;
                                                }
                                                if edit_json_str_singleline(
                                                    ui,
                                                    so,
                                                    "result",
                                                    100.0,
                                                    Some("result"),
                                                    false,
                                                ) {
                                                    changed = true;
                                                }
                                                if edit_json_str_singleline(
                                                    ui,
                                                    so,
                                                    "meaning",
                                                    140.0,
                                                    Some("meaning"),
                                                    false,
                                                ) {
                                                    changed = true;
                                                }
                                                if ui.small_button("删").clicked() {
                                                    rm_st = Some(si);
                                                }
                                            });
                                        }
                                    }
                                    if let Some(i) = rm_st {
                                        steps.remove(i);
                                        changed = true;
                                    }
                                }
                            }
                        }
                        if let Some(i) = rm_ex {
                            examples.remove(i);
                            changed = true;
                        }
                    }
                }
                "wordOrder" => {
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if edit_json_str_singleline(ui, bo, "title", 140.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        ui.label("译文:");
                        if edit_json_str_singleline(ui, bo, "translation", 180.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        if ui.small_button("+ 词块").clicked() {
                            ensure_block_canonical(bo, &btype);
                            let arr = bo.entry("tokens".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({
                                    "id": CourseBundle::next_short_id("gtok"),
                                    "text": "",
                                    "role": "",
                                    "meaning": "",
                                    "optional": false
                                }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(tokens) = bo.get_mut("tokens").and_then(Value::as_array_mut) {
                        let mut rm_tok = None;
                        for (ti, tok) in tokens.iter_mut().enumerate() {
                            if let Some(to) = tok.as_object_mut() {
                                ui.horizontal(|ui| {
                                    if edit_json_str_singleline(
                                        ui,
                                        to,
                                        "text",
                                        100.0,
                                        Some("text"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        to,
                                        "role",
                                        70.0,
                                        Some("role"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    if edit_json_str_singleline(
                                        ui,
                                        to,
                                        "meaning",
                                        90.0,
                                        Some("meaning"),
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                    let mut opt =
                                        to.get("optional").and_then(Value::as_bool).unwrap_or(false);
                                    if ui.checkbox(&mut opt, "可省").changed() {
                                        to.insert("optional".to_string(), Value::Bool(opt));
                                        changed = true;
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_tok = Some(ti);
                                    }
                                });
                            }
                        }
                        if let Some(i) = rm_tok {
                            tokens.remove(i);
                            changed = true;
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("省略切换标签:");
                        if edit_json_str_singleline(
                            ui,
                            bo,
                            "optionalToggleLabel",
                            130.0,
                            None,
                            false,
                        ) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                        ui.label("备注:");
                        if edit_json_str_singleline(ui, bo, "note", 180.0, None, false) {
                            ensure_block_canonical(bo, &btype);
                            changed = true;
                        }
                    });
                }
                _ => {
                    ui.weak(format!("未知块类型 `{btype}`，可在 JSON 视图编辑"));
                }
            }
        });
    }

    if let Some((a, b)) = swap_pair {
        blocks.swap(a, b);
        changed = true;
    } else if let Some(i) = rm_idx {
        blocks.remove(i);
        changed = true;
    }
    changed
}

fn show_inline_items_editor(
    ui: &mut Ui,
    container: &mut serde_json::Map<String, Value>,
    salt: String,
    add_item_type: &mut InteractionType,
    res: &BpResources<'_>,
    media_err: &mut Option<String>,
) -> (bool, bool) {
    let mut edited = false;
    let mut structure_changed = false;
    let count = container
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    egui::CollapsingHeader::new(format!("内联题卡编辑 ({count} 题 · 全 17 题型完整表单)"))
        .id_salt(("inline_items", salt.as_str()))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let cw = clamped_width(ui, 200.0, 120.0);
                ComboBox::from_id_salt(("bp_add_type", salt.as_str()))
                    .selected_text(format!("{} ({})", add_item_type.label(), add_item_type.as_str()))
                    .width(cw)
                    .show_ui(ui, |ui| {
                        for t in InteractionType::ALL {
                            ui.selectable_value(
                                add_item_type,
                                *t,
                                format!("{} ({})", t.label(), t.as_str()),
                            );
                        }
                    });
                if ui.small_button("+ 添加此题型").clicked() {
                    let arr = container
                        .entry("items".to_string())
                        .or_insert_with(|| json!([]));
                    if let Some(a) = arr.as_array_mut() {
                        a.push(add_item_type.default_item_json());
                        edited = true;
                        structure_changed = true;
                    }
                }
            });

            if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                let p = palette(ui.ctx());
                let is_dark = p.bg.r() < 128;
                let len = items.len();
                let mut swap_pair = None;
                let mut rm_idx = None;
                for (idx, item) in items.iter_mut().enumerate() {
                    inset_panel(ui, |ui| {
                        {
                            let rt = item
                                .get("runtimeType")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown");
                            let it_opt = InteractionType::from_str_opt(rt);
                            let label = it_opt.map(|t| t.label()).unwrap_or(rt);
                            let item_accent = it_opt
                                .map(|it| interaction_category_color(it, is_dark))
                                .unwrap_or(p.accent_text);
                            let raw_summary = item
                                .get("prompt")
                                .or_else(|| item.get("sentence"))
                                .or_else(|| item.get("source"))
                                .or_else(|| item.get("statement"))
                                .or_else(|| item.get("targetText"))
                                .or_else(|| item.get("term"))
                                .or_else(|| item.get("wordId"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let summary = truncate_preview(raw_summary, 36);
                            responsive_action_row(
                                ui,
                                340.0,
                                |ui| {
                                    soft_badge(ui, &format!("#{} · {label}", idx + 1), item_accent);
                                    if !summary.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(summary).color(p.text_secondary),
                                            )
                                            .truncate(),
                                        );
                                    }
                                },
                                |ui| {
                                    if icon_only_button(ui, Icon::Trash, 14.0, false)
                                        .on_hover_text("删除题卡")
                                        .clicked()
                                    {
                                        rm_idx = Some(idx);
                                    }
                                    if idx + 1 < len
                                        && icon_only_button(ui, Icon::ChevronDown, 14.0, false)
                                            .on_hover_text("下移")
                                            .clicked()
                                    {
                                        swap_pair = Some((idx, idx + 1));
                                    }
                                    if idx > 0
                                        && icon_only_button(ui, Icon::ChevronUp, 14.0, false)
                                            .on_hover_text("上移")
                                            .clicked()
                                    {
                                        swap_pair = Some((idx - 1, idx));
                                    }
                                },
                            );
                        }
                        egui::CollapsingHeader::new("展开完整题卡字段")
                            .id_salt(("bp_item_full", salt.as_str(), idx))
                            .default_open(false)
                            .show(ui, |ui| {
                                if show_interaction_item_editor_indexed(
                                    ui,
                                    item,
                                    &res.lookup,
                                    &format!("bp_{salt}_{idx}"),
                                    res.course_dir,
                                    media_err,
                                    false,
                                ) {
                                    edited = true;
                                }
                            });
                    });
                    ui.add_space(4.0);
                }
                if let Some((a, b)) = swap_pair {
                    items.swap(a, b);
                    edited = true;
                } else if let Some(i) = rm_idx {
                    items.remove(i);
                    edited = true;
                    structure_changed = true;
                }
            }
        });
    (edited, structure_changed)
}

fn show_stages_overview_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> (bool, bool) {
    let mut edited = false;
    let mut structure_changed = false;
    let is_mastery = lesson.template_type() == TemplateType::Mastery;
    let container_key = if lesson.content.contains_key("subLessons") {
        "subLessons"
    } else {
        "stages"
    };
    let current_len = lesson
        .content
        .get(container_key)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);

    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("阶段结构 ({container_key})")).strong());
        let can_add = !(is_mastery && container_key == "stages" && current_len >= 1);
        if ui
            .add_enabled(can_add, egui::Button::new("+ 新增容器").small())
            .on_disabled_hover_text("Mastery 精通课规范为单阶段结构")
            .clicked()
        {
            let arr = lesson
                .content
                .entry(container_key.to_string())
                .or_insert_with(|| json!([]));
            if let Some(list) = arr.as_array_mut() {
                if container_key == "subLessons" {
                    list.push(json!({
                        "id": CourseBundle::next_short_id("sl"),
                        "name": format!("子课 {}", list.len() + 1),
                        "stages": [{
                            "id": CourseBundle::next_short_id("st"),
                            "name": "阶段 1",
                            "items": []
                        }]
                    }));
                } else {
                    list.push(json!({
                        "id": CourseBundle::next_short_id("st"),
                        "name": format!("阶段 {}", list.len() + 1),
                        "items": []
                    }));
                }
                edited = true;
                structure_changed = true;
            }
        }
        let p_bp = palette(ui.ctx());
        if is_mastery {
            ui.colored_label(p_bp.warn, "Mastery 单阶段约束");
        }
    });

    let p_stage = palette(ui.ctx());
    if let Some(list) = lesson
        .content
        .get_mut(container_key)
        .and_then(Value::as_array_mut)
    {
        let len = list.len();
        let mut swap_pair = None;
        for (idx, item) in list.iter_mut().enumerate() {
            {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("(未命名)");
                let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                let count: usize = item
                    .get("items")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or_else(|| {
                        item.get("stages")
                            .and_then(Value::as_array)
                            .map(|sts| {
                                sts.iter()
                                    .filter_map(|s| s.get("items").and_then(Value::as_array))
                                    .map(Vec::len)
                                    .sum()
                            })
                            .unwrap_or(0)
                    });
                ui.horizontal_wrapped(|ui| {
                    soft_badge(ui, &format!("#{}", idx + 1), p_stage.accent_text);
                    ui.strong(name);
                    ui.monospace(id);
                    ui.label(
                        RichText::new(format!("· {count} 题"))
                            .small()
                            .color(p_stage.text_muted),
                    );
                    if idx > 0 && ui.small_button("↑").clicked() {
                        swap_pair = Some((idx - 1, idx));
                    }
                    if idx + 1 < len && ui.small_button("↓").clicked() {
                        swap_pair = Some((idx, idx + 1));
                    }
                });
            }
            if let Some(obj) = item.as_object_mut() {
                if obj.contains_key("items") || container_key == "stages" {
                    let (ie, isc) = show_inline_items_editor(
                        ui,
                        obj,
                        format!("st_{idx}"),
                        add_item_type,
                        res,
                        media_err,
                    );
                    edited |= ie;
                    structure_changed |= isc;
                } else if let Some(sub_stages) = obj.get_mut("stages").and_then(Value::as_array_mut)
                {
                    for (si, st) in sub_stages.iter_mut().enumerate() {
                        if let Some(so) = st.as_object_mut() {
                            let (ie, isc) = show_inline_items_editor(
                                ui,
                                so,
                                format!("sl_{idx}_{si}"),
                                add_item_type,
                                res,
                                media_err,
                            );
                            edited |= ie;
                            structure_changed |= isc;
                        }
                    }
                }
            }
        }
        if let Some((a, b)) = swap_pair {
            list.swap(a, b);
            edited = true;
        }
    }
    (edited, structure_changed)
}
