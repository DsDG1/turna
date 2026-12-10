//! Visual Blueprint Editor for functional lesson templates:
//! `listening`, `reading`, `dialogue`, `guide`, `mastery`, plus inline 17-type stage editing.
//!
//! Mirrors `tool/gui/src/widgets/lesson_blueprint.py`, `guide_editor.py`,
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
use crate::theme::{BRAND_TEAL, DANGER_RED, WARN_AMBER};
use crate::views::editor::show_interaction_item_editor;

struct BpResources<'a> {
    course_dir: Option<&'a Path>,
    vocab_opts: &'a [(String, String)],
    expr_opts: &'a [(String, String)],
    grammar_opts: &'a [(String, String)],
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
    let res = BpResources {
        course_dir,
        vocab_opts,
        expr_opts,
        grammar_opts,
    };
    let tpl = lesson.template_type();
    ui.horizontal(|ui| {
        let [r, g, b] = tpl.badge_rgb();
        ui.colored_label(
            Color32::from_rgb(r, g, b),
            RichText::new(format!("{} 蓝图", tpl.label())).strong(),
        );
        ui.weak("可视化编排阶段、段落、规范导览块、轮次与全 17 题型完整题卡编辑。");
    });
    ui.separator();

    let mut media_err: Option<String> = None;
    let changed = ScrollArea::vertical()
        .id_salt("blueprint_scroll")
        .show(ui, |ui| match tpl {
            TemplateType::Listening => {
                show_listening_blueprint(ui, lesson, &res, add_item_type, &mut media_err)
            }
            TemplateType::Reading => {
                show_reading_blueprint(ui, lesson, &res, add_item_type, &mut media_err)
            }
            TemplateType::Dialogue => {
                show_dialogue_blueprint(ui, lesson, &res, add_item_type, &mut media_err)
            }
            TemplateType::Guide => show_guide_blueprint(ui, lesson, &res),
            _ => show_stages_overview_blueprint(ui, lesson, &res, add_item_type, &mut media_err),
        })
        .inner;
    (changed, media_err)
}

fn show_listening_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> bool {
    let course_dir = res.course_dir;
    let mut changed = false;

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
                changed = true;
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
        return changed;
    };

    let len = phases.len();
    let mut swap_pair: Option<(usize, usize)> = None;
    let mut remove_idx: Option<usize> = None;

    for (idx, phase) in phases.iter_mut().enumerate() {
        let pid = phase
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let item_count = phase
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_TEAL, RichText::new(format!("#{}", idx + 1)).strong());
                ui.monospace(&pid);
                ui.weak(format!("({item_count} 题)"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("删").on_hover_text("删除此阶段").clicked() {
                        remove_idx = Some(idx);
                    }
                    if idx + 1 < len && ui.small_button("↓").clicked() {
                        swap_pair = Some((idx, idx + 1));
                    }
                    if idx > 0 && ui.small_button("↑").clicked() {
                        swap_pair = Some((idx - 1, idx));
                    }
                });
            });

            if let Some(obj) = phase.as_object_mut() {
                ui.horizontal(|ui| {
                    ui.label("名称:");
                    let mut name = obj
                        .get("name")
                        .or_else(|| obj.get("title"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::singleline(&mut name).desired_width(180.0))
                        .changed()
                    {
                        obj.insert("name".to_string(), Value::String(name));
                        changed = true;
                    }

                    ui.label("阶段类型:");
                    let cur_type = obj
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("dialogue")
                        .to_string();
                    ComboBox::from_id_salt(format!("lp_type_{idx}"))
                        .selected_text(&cur_type)
                        .show_ui(ui, |ui| {
                            // Canonical 3 Flutter listening phase types
                            for (t, desc) in [
                                ("wordPairing", "wordPairing（词汇配对预热）"),
                                ("dialogue", "dialogue（情景听力对话）"),
                                ("summary", "summary（全文回听总结）"),
                            ] {
                                if ui.selectable_label(cur_type == t, desc).clicked() {
                                    obj.insert("type".to_string(), Value::String(t.to_string()));
                                    if t == "summary" {
                                        obj.remove("items");
                                    }
                                    changed = true;
                                }
                            }
                        });
                });

                ui.horizontal(|ui| {
                    ui.label("音频路径 (audioAsset):");
                    let mut audio = obj
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::singleline(&mut audio).desired_width(240.0))
                        .changed()
                    {
                        obj.insert("audioAsset".to_string(), Value::String(audio));
                        changed = true;
                    }
                    if ui
                        .small_button("选音频")
                        .on_hover_text("选择本地音频并安全拷入 media/audio/")
                        .clicked()
                    {
                        match pick_course_media_file(course_dir, MediaKind::Audio, Some("audio")) {
                            Ok(Some(rel)) => {
                                obj.insert("audioAsset".to_string(), Value::String(rel));
                                changed = true;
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
                        ui.colored_label(WARN_AMBER, "缺音频");
                    }
                });

                ui.label("原文文本 (transcript):");
                let mut transcript = obj
                    .get("transcript")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(
                        TextEdit::multiline(&mut transcript)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    obj.insert("transcript".to_string(), Value::String(transcript));
                    changed = true;
                }

                let active_type = obj.get("type").and_then(Value::as_str).unwrap_or("dialogue");
                if active_type == "summary" {
                    ui.weak("ℹ summary（全文回听总结）阶段按规范不含互动题目。");
                } else if show_inline_items_editor(
                    ui,
                    obj,
                    format!("lp_{idx}"),
                    add_item_type,
                    res,
                    media_err,
                ) {
                    changed = true;
                }
            }
        });
        ui.add_space(6.0);
    }

    if let Some((a, b)) = swap_pair {
        phases.swap(a, b);
        changed = true;
    } else if let Some(idx) = remove_idx {
        phases.remove(idx);
        changed = true;
    }
    changed
}

fn show_reading_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> bool {
    let course_dir = res.course_dir;
    let mut changed = false;

    let passage = lesson
        .content
        .entry("readingPassage".to_string())
        .or_insert_with(|| {
            json!({
                "title": "",
                "paragraphs": [],
                "difficulty": 1
            })
        });

    if let Some(obj) = passage.as_object_mut() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(
                RichText::new("阅读篇章 (readingPassage)")
                    .strong()
                    .color(BRAND_TEAL),
            );
            ui.horizontal(|ui| {
                ui.label("标题:");
                let mut title = obj
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(TextEdit::singleline(&mut title).desired_width(260.0))
                    .changed()
                {
                    obj.insert("title".to_string(), Value::String(title));
                    changed = true;
                }

                ui.label("难度 (1-5):");
                let mut diff = obj.get("difficulty").and_then(Value::as_i64).unwrap_or(1) as i32;
                if ui.add(egui::DragValue::new(&mut diff).range(1..=5)).changed() {
                    obj.insert("difficulty".to_string(), json!(diff));
                    changed = true;
                }
            });

            ui.horizontal(|ui| {
                ui.label("插图 (imageAsset):");
                let mut img = obj
                    .get("imageAsset")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(TextEdit::singleline(&mut img).desired_width(220.0))
                    .changed()
                {
                    if img.trim().is_empty() {
                        obj.remove("imageAsset");
                    } else {
                        obj.insert("imageAsset".to_string(), Value::String(img));
                    }
                    changed = true;
                }
                if ui.small_button("选图").clicked() {
                    match pick_course_media_file(course_dir, MediaKind::Image, Some("images")) {
                        Ok(Some(rel)) => {
                            obj.insert("imageAsset".to_string(), Value::String(rel));
                            changed = true;
                        }
                        Ok(None) => {}
                        Err(e) => *media_err = Some(format!("图片导入失败: {e}")),
                    }
                }
                ui.label("图注 (imageAlt):");
                let mut alt = obj
                    .get("imageAlt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(TextEdit::singleline(&mut alt).desired_width(180.0))
                    .changed()
                {
                    if alt.trim().is_empty() {
                        obj.remove("imageAlt");
                    } else {
                        obj.insert("imageAlt".to_string(), Value::String(alt));
                    }
                    changed = true;
                }
            });

            ui.horizontal_wrapped(|ui| {
                ui.label("关联词 ID:");
                let mut linked_w: Vec<String> = obj
                    .get("linkedWordIds")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let mut lw_changed = false;
                let mut rm_w = None;
                for (wi, wid) in linked_w.iter().enumerate() {
                    let lbl = res
                        .vocab_opts
                        .iter()
                        .find(|(id, _)| id == wid)
                        .map(|(_, l)| l.as_str())
                        .unwrap_or(wid.as_str());
                    if ui.small_button(format!("{lbl} ×")).clicked() {
                        rm_w = Some(wi);
                    }
                }
                if let Some(i) = rm_w {
                    linked_w.remove(i);
                    lw_changed = true;
                }
                ComboBox::from_id_salt("reading_add_linked_word")
                    .selected_text("+ 选关联词...")
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for (id, lbl) in res.vocab_opts {
                            if !linked_w.contains(id) && ui.selectable_label(false, lbl).clicked() {
                                linked_w.push(id.clone());
                                lw_changed = true;
                            }
                        }
                    });
                if lw_changed {
                    if linked_w.is_empty() {
                        obj.remove("linkedWordIds");
                    } else {
                        obj.insert(
                            "linkedWordIds".to_string(),
                            Value::Array(linked_w.into_iter().map(Value::String).collect()),
                        );
                    }
                    changed = true;
                }

                ui.separator();
                ui.label("关联表达 ID:");
                let mut linked_e: Vec<String> = obj
                    .get("linkedExpressionIds")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let mut le_changed = false;
                let mut rm_e = None;
                for (ei, eid) in linked_e.iter().enumerate() {
                    let lbl = res
                        .expr_opts
                        .iter()
                        .find(|(id, _)| id == eid)
                        .map(|(_, l)| l.as_str())
                        .unwrap_or(eid.as_str());
                    if ui.small_button(format!("{lbl} ×")).clicked() {
                        rm_e = Some(ei);
                    }
                }
                if let Some(i) = rm_e {
                    linked_e.remove(i);
                    le_changed = true;
                }
                ComboBox::from_id_salt("reading_add_linked_expr")
                    .selected_text("+ 选关联表达...")
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for (id, lbl) in res.expr_opts {
                            if !linked_e.contains(id) && ui.selectable_label(false, lbl).clicked() {
                                linked_e.push(id.clone());
                                le_changed = true;
                            }
                        }
                    });
                if le_changed {
                    if linked_e.is_empty() {
                        obj.remove("linkedExpressionIds");
                    } else {
                        obj.insert(
                            "linkedExpressionIds".to_string(),
                            Value::Array(linked_e.into_iter().map(Value::String).collect()),
                        );
                    }
                    changed = true;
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
                            if ui.add(TextEdit::singleline(surf).desired_width(140.0)).changed() {
                                map_changed = true;
                            }
                            ui.label("→ 词条:");
                            let prev_w = wid.clone();
                            let w_lbl = res
                                .vocab_opts
                                .iter()
                                .find(|(id, _)| id == wid)
                                .map(|(_, l)| l.as_str())
                                .unwrap_or(if wid.is_empty() { "(选择词条)" } else { wid.as_str() });
                            ComboBox::from_id_salt(format!("wfm_word_{idx}"))
                                .selected_text(w_lbl)
                                .width(200.0)
                                .show_ui(ui, |ui| {
                                    for (id, lbl) in res.vocab_opts {
                                        ui.selectable_value(wid, id.clone(), lbl);
                                    }
                                });
                            if *wid != prev_w {
                                map_changed = true;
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
                        changed = true;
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
                        changed = true;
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
                        let mut text = para.as_str().unwrap_or("").to_string();
                        if ui
                            .add(
                                TextEdit::multiline(&mut text)
                                    .desired_rows(2)
                                    .desired_width(ui.available_width() - 90.0),
                            )
                            .changed()
                        {
                            *para = Value::String(text);
                            changed = true;
                        }
                        ui.vertical(|ui| {
                            if idx > 0 && ui.small_button("↑").clicked() {
                                swap_pair = Some((idx - 1, idx));
                            }
                            if idx + 1 < len && ui.small_button("↓").clicked() {
                                swap_pair = Some((idx, idx + 1));
                            }
                            if ui.small_button("删").clicked() {
                                remove_idx = Some(idx);
                            }
                        });
                    });
                    ui.add_space(4.0);
                }

                if let Some((a, b)) = swap_pair {
                    arr.swap(a, b);
                    changed = true;
                } else if let Some(idx) = remove_idx {
                    arr.remove(idx);
                    changed = true;
                }
            }
        });
    }

    ui.add_space(8.0);
    if show_stages_overview_blueprint(ui, lesson, res, add_item_type, media_err) {
        changed = true;
    }
    changed
}

fn show_dialogue_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> bool {
    let course_dir = res.course_dir;
    let mut changed = false;

    // Collect valid stage interaction IDs to detect dangling `interactionId` references
    let valid_item_ids: HashSet<String> = lesson
        .content
        .get("stages")
        .and_then(Value::as_array)
        .map(|sts| {
            sts.iter()
                .filter_map(|s| s.get("items").and_then(Value::as_array))
                .flatten()
                .filter_map(|it| it.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut add_linked_item_for_turn: Option<String> = None;

    let scene = lesson
        .content
        .entry("dialogueScene".to_string())
        .or_insert_with(|| {
            json!({
                "id": CourseBundle::next_short_id("scene"),
                "title": "",
                "characters": [],
                "turns": []
            })
        });

    if let Some(obj) = scene.as_object_mut() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(
                RichText::new("情景对话场景 (dialogueScene)")
                    .strong()
                    .color(BRAND_TEAL),
            );
            ui.horizontal(|ui| {
                ui.label("场景标题:");
                let mut title = obj
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(TextEdit::singleline(&mut title).desired_width(260.0))
                    .changed()
                {
                    obj.insert("title".to_string(), Value::String(title));
                    changed = true;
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
                        changed = true;
                    }
                }
            });
            let mut char_ids: Vec<String> = Vec::new();
            if let Some(chars) = obj.get_mut("characters").and_then(Value::as_array_mut) {
                let mut rm_char = None;
                for (i, ch) in chars.iter_mut().enumerate() {
                    if let Some(co) = ch.as_object_mut() {
                        ui.horizontal(|ui| {
                            let mut cid = co
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let mut cname = co
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let mut img = co
                                .get("imageAsset")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            ui.label("ID:");
                            if ui.add(TextEdit::singleline(&mut cid).desired_width(80.0)).changed() {
                                co.insert("id".to_string(), Value::String(cid.clone()));
                                changed = true;
                            }
                            char_ids.push(cid);
                            ui.label("名:");
                            if ui.add(TextEdit::singleline(&mut cname).desired_width(100.0)).changed() {
                                co.insert("name".to_string(), Value::String(cname));
                                changed = true;
                            }
                            ui.label("头像:");
                            if ui
                                .add(
                                    TextEdit::singleline(&mut img)
                                        .hint_text("media/images/...")
                                        .desired_width(140.0),
                                )
                                .changed()
                            {
                                if img.trim().is_empty() {
                                    co.remove("imageAsset");
                                } else {
                                    co.insert("imageAsset".to_string(), Value::String(img));
                                }
                                changed = true;
                            }
                            if ui.small_button("选图").clicked() {
                                match pick_course_media_file(
                                    course_dir,
                                    MediaKind::Image,
                                    Some("images"),
                                ) {
                                    Ok(Some(rel)) => {
                                        co.insert("imageAsset".to_string(), Value::String(rel));
                                        changed = true;
                                    }
                                    Ok(None) => {}
                                    Err(e) => *media_err = Some(format!("头像导入失败: {e}")),
                                }
                            }
                            if ui.small_button("删").clicked() {
                                rm_char = Some(i);
                            }
                        });
                    }
                }
                if let Some(i) = rm_char {
                    chars.remove(i);
                    changed = true;
                }
            }

            // Turns (dialogue lines & interactive response turns)
            let default_spk = char_ids
                .first()
                .cloned()
                .unwrap_or_else(|| "ayse".to_string());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("对话轮次 (turns)").strong());
                if ui.small_button("+ 新增对白轮次").clicked() {
                    let turns = obj.entry("turns".to_string()).or_insert_with(|| json!([]));
                    if let Some(arr) = turns.as_array_mut() {
                        arr.push(json!({
                            "id": CourseBundle::next_short_id("turn"),
                            "speakerId": default_spk,
                            "text": ""
                        }));
                        changed = true;
                    }
                }
                if ui
                    .small_button("+ 新增互动回应轮次")
                    .on_hover_text("同时在下方 stages 中新建一道关联互动题")
                    .clicked()
                {
                    let new_item_id = CourseBundle::next_short_id("mc");
                    let turns = obj.entry("turns".to_string()).or_insert_with(|| json!([]));
                    if let Some(arr) = turns.as_array_mut() {
                        arr.push(json!({
                            "id": CourseBundle::next_short_id("turn"),
                            "speakerId": default_spk,
                            "interactionId": new_item_id
                        }));
                        add_linked_item_for_turn = Some(new_item_id);
                        changed = true;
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
                            let mut spk = to
                                .get("speakerId")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let prev_spk = spk.clone();
                            if !char_ids.is_empty() {
                                ComboBox::from_id_salt(format!("dlg_turn_spk_{idx}"))
                                    .selected_text(if spk.is_empty() { "(角色)" } else { &spk })
                                    .width(92.0)
                                    .show_ui(ui, |ui| {
                                        for cid in &char_ids {
                                            ui.selectable_value(&mut spk, cid.clone(), cid);
                                        }
                                    });
                                if spk != prev_spk {
                                    to.insert("speakerId".to_string(), Value::String(spk.clone()));
                                    changed = true;
                                }
                            } else if ui.add(TextEdit::singleline(&mut spk).desired_width(80.0)).changed() {
                                to.insert("speakerId".to_string(), Value::String(spk.clone()));
                                changed = true;
                            }
                            if !spk.is_empty() && !char_ids.is_empty() && !char_ids.contains(&spk) {
                                ui.colored_label(WARN_AMBER, "未定义角色");
                            }
                            if let Some(iid) = to
                                .get("interactionId")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                            {
                                let mut iid_edit = iid.clone();
                                let prev_iid = iid_edit.clone();
                                ui.colored_label(BRAND_TEAL, "关联互动题:");
                                let mut sorted_ids: Vec<&String> = valid_item_ids.iter().collect();
                                sorted_ids.sort();
                                ComboBox::from_id_salt(format!("dlg_turn_iid_{idx}"))
                                    .selected_text(&iid_edit)
                                    .width(135.0)
                                    .show_ui(ui, |ui| {
                                        for cand in sorted_ids {
                                            ui.selectable_value(&mut iid_edit, cand.clone(), cand);
                                        }
                                    });
                                if iid_edit != prev_iid {
                                    to.insert("interactionId".to_string(), Value::String(iid_edit.clone()));
                                    changed = true;
                                }
                                if !valid_item_ids.contains(&iid_edit) {
                                    ui.colored_label(DANGER_RED, "悬空引用");
                                }
                            } else {
                                let mut text = to
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                if ui.add(TextEdit::singleline(&mut text).desired_width(260.0)).changed() {
                                    to.insert("text".to_string(), Value::String(text));
                                    changed = true;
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
                    changed = true;
                } else if let Some(i) = rm_turn {
                    turns.remove(i);
                    changed = true;
                }
            }
        });
    }

    if let Some(item_id) = add_linked_item_for_turn {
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
    }

    ui.add_space(8.0);
    if show_stages_overview_blueprint(ui, lesson, res, add_item_type, media_err) {
        changed = true;
    }

    changed
}

fn show_guide_blueprint(ui: &mut Ui, lesson: &mut Lesson, res: &BpResources<'_>) -> bool {
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("导览分页 (pages · Flutter 规范 Schema)").strong());
        if ui.button("+ 新增分页").clicked() {
            let pages = lesson
                .content
                .entry("pages".to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = pages.as_array_mut() {
                arr.push(default_guide_page(&format!("第 {} 页", arr.len() + 1)));
                changed = true;
            }
        }
    });
    ui.add_space(6.0);

    let Some(pages) = lesson.content.get_mut("pages").and_then(Value::as_array_mut) else {
        ui.weak("暂无分页，点击「+ 新增分页」开始编辑导览内容。");
        return changed;
    };

    let len = pages.len();
    let mut swap_pair = None;
    let mut rm_idx = None;

    for (idx, page) in pages.iter_mut().enumerate() {
        if let Some(obj) = page.as_object_mut() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(BRAND_TEAL, RichText::new(format!("Page {}", idx + 1)).strong());
                    let mut title = obj
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::singleline(&mut title).desired_width(240.0))
                        .changed()
                    {
                        obj.insert("title".to_string(), Value::String(title));
                        changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("删").clicked() {
                            rm_idx = Some(idx);
                        }
                        if idx + 1 < len && ui.small_button("↓").clicked() {
                            swap_pair = Some((idx, idx + 1));
                        }
                        if idx > 0 && ui.small_button("↑").clicked() {
                            swap_pair = Some((idx - 1, idx));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("眉标 (kicker):");
                    let mut kicker = obj
                        .get("kicker")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::singleline(&mut kicker).desired_width(180.0))
                        .changed()
                    {
                        obj.insert("kicker".to_string(), Value::String(kicker));
                        changed = true;
                    }
                    ui.label("下一页文案 (nextLabel):");
                    let mut next_lbl = obj
                        .get("nextLabel")
                        .or_else(|| obj.get("ctaLabel"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::singleline(&mut next_lbl).desired_width(130.0))
                        .changed()
                    {
                        if next_lbl.trim().is_empty() {
                            obj.remove("nextLabel");
                        } else {
                            obj.insert("nextLabel".to_string(), Value::String(next_lbl));
                        }
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("跳转课时 (nextLessonId):");
                    let mut nl = obj
                        .get("nextLessonId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui.add(TextEdit::singleline(&mut nl).desired_width(140.0)).changed() {
                        if nl.trim().is_empty() {
                            obj.remove("nextLessonId");
                        } else {
                            obj.insert("nextLessonId".to_string(), Value::String(nl));
                        }
                        changed = true;
                    }
                    ui.label("子课 ID (nextSubLessonId):");
                    let mut nsl = obj
                        .get("nextSubLessonId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui.add(TextEdit::singleline(&mut nsl).desired_width(140.0)).changed() {
                        if nsl.trim().is_empty() {
                            obj.remove("nextSubLessonId");
                        } else {
                            obj.insert("nextSubLessonId".to_string(), Value::String(nsl));
                        }
                        changed = true;
                    }
                });

                let mut intro = obj
                    .get("intro")
                    .or_else(|| obj.get("body"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(
                        TextEdit::multiline(&mut intro)
                            .hint_text("本页导语 (intro)...")
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    obj.insert("intro".to_string(), Value::String(intro));
                    changed = true;
                }

                ui.add_space(4.0);
                if show_guide_blocks_editor(ui, obj, idx, res) {
                    changed = true;
                }
            });
            ui.add_space(6.0);
        }
    }

    if let Some((a, b)) = swap_pair {
        pages.swap(a, b);
        changed = true;
    } else if let Some(i) = rm_idx {
        pages.remove(i);
        changed = true;
    }

    changed
}

fn show_guide_blocks_editor(
    ui: &mut Ui,
    page_obj: &mut serde_json::Map<String, Value>,
    page_idx: usize,
    res: &BpResources<'_>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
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
        let bid = bo
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_TEAL, format!("Block #{} [{btype}]", b_idx + 1));
                if !bid.is_empty() {
                    ui.monospace(&bid);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("删").clicked() {
                        rm_idx = Some(b_idx);
                    }
                    if b_idx + 1 < len && ui.small_button("↓").clicked() {
                        swap_pair = Some((b_idx, b_idx + 1));
                    }
                    if b_idx > 0 && ui.small_button("↑").clicked() {
                        swap_pair = Some((b_idx - 1, b_idx));
                    }
                });
            });

            // Normalize legacy `"type"` -> canonical `"runtimeType"` when edited
            let ensure_canonical = |map: &mut serde_json::Map<String, Value>| {
                map.remove("type");
                map.insert("runtimeType".to_string(), Value::String(btype.clone()));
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
            };

            match btype.as_str() {
                "text" => {
                    let mut title = bo
                        .get("title")
                        .or_else(|| bo.get("heading"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ui.horizontal(|ui| {
                        ui.label("标题 (title):");
                        if ui.add(TextEdit::singleline(&mut title).desired_width(240.0)).changed() {
                            ensure_canonical(bo);
                            bo.remove("heading");
                            bo.insert("title".to_string(), Value::String(title));
                            changed = true;
                        }
                    });
                    let mut body = bo
                        .get("body")
                        .or_else(|| bo.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(
                            TextEdit::multiline(&mut body)
                                .hint_text("正文 (body)...")
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        ensure_canonical(bo);
                        bo.remove("text");
                        bo.insert("body".to_string(), Value::String(body));
                        changed = true;
                    }
                }
                "terms" => {
                    let mut title = bo
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mut compact = bo.get("compact").and_then(Value::as_bool).unwrap_or(false);
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if ui.add(TextEdit::singleline(&mut title).desired_width(180.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("title".to_string(), Value::String(title));
                            changed = true;
                        }
                        if ui.checkbox(&mut compact, "紧凑模式 (compact)").changed() {
                            ensure_canonical(bo);
                            bo.insert("compact".to_string(), Value::Bool(compact));
                            changed = true;
                        }
                        if ui.small_button("+ 词条").clicked() {
                            ensure_canonical(bo);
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
                                    let mut t = io
                                        .get("text")
                                        .or_else(|| io.get("term"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let mut tr = io
                                        .get("translation")
                                        .or_else(|| io.get("meaning"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let mut n = io
                                        .get("note")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let mut speech = io
                                        .get("speechText")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let mut wid = io
                                        .get("wordId")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    if ui.add(TextEdit::singleline(&mut t).hint_text("词形").desired_width(100.0)).changed() {
                                        io.remove("term");
                                        io.insert("text".to_string(), Value::String(t));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut tr).hint_text("翻译").desired_width(110.0)).changed() {
                                        io.remove("meaning");
                                        io.insert("translation".to_string(), Value::String(tr));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut n).hint_text("备注").desired_width(100.0)).changed() {
                                        io.insert("note".to_string(), Value::String(n));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut speech).hint_text("朗读文本").desired_width(95.0)).changed() {
                                        if speech.is_empty() {
                                            io.remove("speechText");
                                        } else {
                                            io.insert("speechText".to_string(), Value::String(speech));
                                        }
                                        changed = true;
                                    }
                                    let prev_wid = wid.clone();
                                    ComboBox::from_id_salt(format!("gb_term_wid_{page_idx}_{b_idx}_{i}"))
                                        .selected_text(if wid.is_empty() { "(关联词)" } else { &wid })
                                        .width(105.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut wid, String::new(), "(无)");
                                            for (id, lbl) in res.vocab_opts {
                                                ui.selectable_value(&mut wid, id.clone(), lbl);
                                            }
                                        });
                                    if wid != prev_wid {
                                        if wid.is_empty() {
                                            io.remove("wordId");
                                        } else {
                                            io.insert("wordId".to_string(), Value::String(wid));
                                        }
                                        changed = true;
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
                    let mut title = bo.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut instr = bo
                        .get("instruction")
                        .or_else(|| bo.get("prompt"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mut comp = bo
                        .get("completionNote")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if ui.add(TextEdit::singleline(&mut title).desired_width(140.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("title".to_string(), Value::String(title));
                            changed = true;
                        }
                        ui.label("说明:");
                        if ui.add(TextEdit::singleline(&mut instr).desired_width(220.0)).changed() {
                            ensure_canonical(bo);
                            bo.remove("prompt");
                            bo.insert("instruction".to_string(), Value::String(instr));
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.strong("分类桶 (categories):");
                        if ui.small_button("+ 分类桶").clicked() {
                            ensure_canonical(bo);
                            let arr = bo.entry("categories".to_string()).or_insert_with(|| json!([]));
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
                                let cid = co.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                let mut clbl = co.get("label").and_then(Value::as_str).unwrap_or("").to_string();
                                let mut cdesc = co.get("description").and_then(Value::as_str).unwrap_or("").to_string();
                                ui.horizontal(|ui| {
                                    ui.monospace(&cid);
                                    if ui.add(TextEdit::singleline(&mut clbl).hint_text("label").desired_width(110.0)).changed() {
                                        co.insert("label".to_string(), Value::String(clbl.clone()));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut cdesc).hint_text("description").desired_width(160.0)).changed() {
                                        co.insert("description".to_string(), Value::String(cdesc));
                                        changed = true;
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_cat = Some(i);
                                    }
                                });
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
                            ensure_canonical(bo);
                            let default_cid = cat_opts.first().map(|(id, _)| id.clone()).unwrap_or_default();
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
                                    let mut txt = co.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut cid = co.get("categoryId").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut hl = co.get("highlight").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut hint = co.get("hint").and_then(Value::as_str).unwrap_or("").to_string();
                                    if ui.add(TextEdit::singleline(&mut txt).hint_text("词/句").desired_width(105.0)).changed() {
                                        co.insert("text".to_string(), Value::String(txt));
                                        changed = true;
                                    }
                                    let prev_cid = cid.clone();
                                    let cur_lbl = cat_opts
                                        .iter()
                                        .find(|(id, _)| id == &cid)
                                        .map(|(_, l)| l.as_str())
                                        .unwrap_or(if cid.is_empty() { "(选分类)" } else { cid.as_str() });
                                    ComboBox::from_id_salt(format!("gb_cls_{page_idx}_{b_idx}_{i}"))
                                        .selected_text(cur_lbl)
                                        .width(105.0)
                                        .show_ui(ui, |ui| {
                                            for (opt_id, opt_lbl) in &cat_opts {
                                                ui.selectable_value(&mut cid, opt_id.clone(), opt_lbl);
                                            }
                                        });
                                    if cid != prev_cid {
                                        co.insert("categoryId".to_string(), Value::String(cid));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut hl).hint_text("高亮字母").desired_width(65.0)).changed() {
                                        co.insert("highlight".to_string(), Value::String(hl));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut hint).hint_text("提示 (hint)").desired_width(110.0)).changed() {
                                        co.insert("hint".to_string(), Value::String(hint));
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
                        if ui.add(TextEdit::singleline(&mut comp).desired_width(260.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("completionNote".to_string(), Value::String(comp));
                            changed = true;
                        }
                    });
                }
                "suffixBuilder" => {
                    let mut title = bo.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut instr = bo.get("instruction").and_then(Value::as_str).unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if ui.add(TextEdit::singleline(&mut title).desired_width(140.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("title".to_string(), Value::String(title));
                            changed = true;
                        }
                        ui.label("说明:");
                        if ui.add(TextEdit::singleline(&mut instr).desired_width(200.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("instruction".to_string(), Value::String(instr));
                            changed = true;
                        }
                        if ui.small_button("+ 示例词根").clicked() {
                            ensure_canonical(bo);
                            let arr = bo.entry("examples".to_string()).or_insert_with(|| json!([]));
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
                                    let mut root = eo.get("root").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut rm = eo.get("rootMeaning").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut lbl = eo.get("label").and_then(Value::as_str).unwrap_or("").to_string();
                                    ui.label("词根:");
                                    if ui.add(TextEdit::singleline(&mut root).desired_width(80.0)).changed() {
                                        eo.insert("root".to_string(), Value::String(root));
                                        changed = true;
                                    }
                                    ui.label("原义:");
                                    if ui.add(TextEdit::singleline(&mut rm).desired_width(80.0)).changed() {
                                        eo.insert("rootMeaning".to_string(), Value::String(rm));
                                        changed = true;
                                    }
                                    ui.label("标签:");
                                    if ui.add(TextEdit::singleline(&mut lbl).desired_width(100.0)).changed() {
                                        eo.insert("label".to_string(), Value::String(lbl));
                                        changed = true;
                                    }
                                    if ui.small_button("+ 步进").clicked() {
                                        let st = eo.entry("steps".to_string()).or_insert_with(|| json!([]));
                                        if let Some(a) = st.as_array_mut() {
                                            a.push(json!({ "suffix": "", "result": "", "meaning": "" }));
                                            changed = true;
                                        }
                                    }
                                    if ui.small_button("删").clicked() {
                                        rm_ex = Some(ei);
                                    }
                                });
                                if let Some(steps) = eo.get_mut("steps").and_then(Value::as_array_mut) {
                                    let mut rm_st = None;
                                    for (si, st) in steps.iter_mut().enumerate() {
                                        if let Some(so) = st.as_object_mut() {
                                            ui.horizontal(|ui| {
                                                ui.add_space(16.0);
                                                let mut suf = so.get("suffix").and_then(Value::as_str).unwrap_or("").to_string();
                                                let mut res = so.get("result").and_then(Value::as_str).unwrap_or("").to_string();
                                                let mut m = so.get("meaning").and_then(Value::as_str).unwrap_or("").to_string();
                                                if ui.add(TextEdit::singleline(&mut suf).hint_text("suffix").desired_width(70.0)).changed() {
                                                    so.insert("suffix".to_string(), Value::String(suf));
                                                    changed = true;
                                                }
                                                if ui.add(TextEdit::singleline(&mut res).hint_text("result").desired_width(100.0)).changed() {
                                                    so.insert("result".to_string(), Value::String(res));
                                                    changed = true;
                                                }
                                                if ui.add(TextEdit::singleline(&mut m).hint_text("meaning").desired_width(140.0)).changed() {
                                                    so.insert("meaning".to_string(), Value::String(m));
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
                    let mut title = bo.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut trans = bo.get("translation").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut opt_lbl = bo.get("optionalToggleLabel").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut note = bo.get("note").and_then(Value::as_str).unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if ui.add(TextEdit::singleline(&mut title).desired_width(140.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("title".to_string(), Value::String(title));
                            changed = true;
                        }
                        ui.label("译文:");
                        if ui.add(TextEdit::singleline(&mut trans).desired_width(180.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("translation".to_string(), Value::String(trans));
                            changed = true;
                        }
                        if ui.small_button("+ 词块").clicked() {
                            ensure_canonical(bo);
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
                                    let mut text = to.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut role = to.get("role").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut m = to.get("meaning").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut opt = to.get("optional").and_then(Value::as_bool).unwrap_or(false);
                                    if ui.add(TextEdit::singleline(&mut text).hint_text("text").desired_width(100.0)).changed() {
                                        to.insert("text".to_string(), Value::String(text));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut role).hint_text("role").desired_width(70.0)).changed() {
                                        to.insert("role".to_string(), Value::String(role));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut m).hint_text("meaning").desired_width(90.0)).changed() {
                                        to.insert("meaning".to_string(), Value::String(m));
                                        changed = true;
                                    }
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
                        if ui.add(TextEdit::singleline(&mut opt_lbl).desired_width(130.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("optionalToggleLabel".to_string(), Value::String(opt_lbl));
                            changed = true;
                        }
                        ui.label("备注:");
                        if ui.add(TextEdit::singleline(&mut note).desired_width(180.0)).changed() {
                            ensure_canonical(bo);
                            bo.insert("note".to_string(), Value::String(note));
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
) -> bool {
    let mut changed = false;
    let count = container
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    egui::CollapsingHeader::new(format!("内联题卡编辑 ({count} 题 · 全 17 题型完整表单)"))
        .id_salt(format!("inline_items_{salt}"))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ComboBox::from_id_salt(format!("bp_add_type_{salt}"))
                    .selected_text(format!("{} ({})", add_item_type.label(), add_item_type.as_str()))
                    .width(200.0)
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
                        changed = true;
                    }
                }
            });

            if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                let len = items.len();
                let mut swap_pair = None;
                let mut rm_idx = None;
                for (idx, item) in items.iter_mut().enumerate() {
                    let rt = item
                        .get("runtimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string();
                    let label = InteractionType::from_str_opt(&rt)
                        .map(|t| t.label())
                        .unwrap_or(rt.as_str());
                    let summary = item
                        .get("prompt")
                        .or_else(|| item.get("sentence"))
                        .or_else(|| item.get("source"))
                        .or_else(|| item.get("statement"))
                        .or_else(|| item.get("targetText"))
                        .or_else(|| item.get("term"))
                        .or_else(|| item.get("wordId"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .chars()
                        .take(36)
                        .collect::<String>();
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(BRAND_TEAL, format!("#{} [{}]", idx + 1, label));
                            if !summary.is_empty() {
                                ui.weak(&summary);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("删").clicked() {
                                    rm_idx = Some(idx);
                                }
                                if idx + 1 < len && ui.small_button("↓").clicked() {
                                    swap_pair = Some((idx, idx + 1));
                                }
                                if idx > 0 && ui.small_button("↑").clicked() {
                                    swap_pair = Some((idx - 1, idx));
                                }
                            });
                        });
                        egui::CollapsingHeader::new("展开完整题卡字段")
                            .id_salt(format!("bp_item_full_{salt}_{idx}"))
                            .default_open(false)
                            .show(ui, |ui| {
                                if show_interaction_item_editor(
                                    ui,
                                    item,
                                    res.vocab_opts,
                                    res.expr_opts,
                                    res.grammar_opts,
                                    &format!("bp_{salt}_{idx}"),
                                    res.course_dir,
                                    media_err,
                                ) {
                                    changed = true;
                                }
                            });
                    });
                }
                if let Some((a, b)) = swap_pair {
                    items.swap(a, b);
                    changed = true;
                } else if let Some(i) = rm_idx {
                    items.remove(i);
                    changed = true;
                }
            }
        });
    changed
}

fn show_stages_overview_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    res: &BpResources<'_>,
    add_item_type: &mut InteractionType,
    media_err: &mut Option<String>,
) -> bool {
    let mut changed = false;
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
                changed = true;
            }
        }
        if is_mastery {
            ui.colored_label(WARN_AMBER, "Mastery 单阶段约束");
        }
    });

    if let Some(list) = lesson
        .content
        .get_mut(container_key)
        .and_then(Value::as_array_mut)
    {
        let len = list.len();
        let mut swap_pair = None;
        for (idx, item) in list.iter_mut().enumerate() {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("(未命名)")
                .to_string();
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let count = item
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
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_TEAL, format!("#{}", idx + 1));
                ui.strong(&name);
                ui.monospace(&id);
                ui.weak(format!("· {count} 题"));
                if idx > 0 && ui.small_button("↑").clicked() {
                    swap_pair = Some((idx - 1, idx));
                }
                if idx + 1 < len && ui.small_button("↓").clicked() {
                    swap_pair = Some((idx, idx + 1));
                }
            });
            if let Some(obj) = item.as_object_mut() {
                if obj.contains_key("items") || container_key == "stages" {
                    if show_inline_items_editor(
                        ui,
                        obj,
                        format!("st_{idx}"),
                        add_item_type,
                        res,
                        media_err,
                    ) {
                        changed = true;
                    }
                } else if let Some(sub_stages) = obj.get_mut("stages").and_then(Value::as_array_mut)
                {
                    for (si, st) in sub_stages.iter_mut().enumerate() {
                        if let Some(so) = st.as_object_mut() {
                            if show_inline_items_editor(
                                ui,
                                so,
                                format!("sl_{idx}_{si}"),
                                add_item_type,
                                res,
                                media_err,
                            ) {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        if let Some((a, b)) = swap_pair {
            list.swap(a, b);
            changed = true;
        }
    }
    changed
}
