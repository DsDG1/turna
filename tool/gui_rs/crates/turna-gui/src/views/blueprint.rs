//! Visual Blueprint Editor for functional lesson templates:
//! `listening`, `reading`, `dialogue`, `guide` (plus fallback summary for others).
//!
//! Mirrors `tool/gui/src/widgets/lesson_blueprint.py`, `guide_editor.py`,
//! and `reading_passage_panel.py`.

use std::path::Path;

use egui::{Color32, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use turna_course_core::{CourseBundle, InteractionType, Lesson, MediaKind, TemplateType};

use crate::dialogs::pick_course_media_file;
use crate::theme::{BRAND_TEAL, WARN_AMBER};

/// Render the visual blueprint for `lesson`. Returns `true` if `lesson.content` was mutated.
/// Caller (`editor.rs`) captures pre-frame snapshot and pushes Undo if mutated.
pub fn show_lesson_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    course_dir: Option<&Path>,
) -> bool {
    let tpl = lesson.template_type();
    ui.horizontal(|ui| {
        let [r, g, b] = tpl.badge_rgb();
        ui.colored_label(
            Color32::from_rgb(r, g, b),
            RichText::new(format!("🎨 {} 蓝图", tpl.label())).strong(),
        );
        ui.weak("可视化编排阶段、段落、导览块、轮次与内联题项；完整 Schema 字段可切至「高级编辑」。");
    });
    ui.separator();

    ScrollArea::vertical()
        .id_salt("blueprint_scroll")
        .show(ui, |ui| match tpl {
            TemplateType::Listening => show_listening_blueprint(ui, lesson, course_dir),
            TemplateType::Reading => show_reading_blueprint(ui, lesson, course_dir),
            TemplateType::Dialogue => show_dialogue_blueprint(ui, lesson),
            TemplateType::Guide => show_guide_blueprint(ui, lesson),
            _ => show_stages_overview_blueprint(ui, lesson),
        })
        .inner
}

fn show_listening_blueprint(
    ui: &mut Ui,
    lesson: &mut Lesson,
    course_dir: Option<&Path>,
) -> bool {
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("🎧 听力阶段流程 (listeningPhases)").strong());
        if ui.button("➕ 新增听力阶段").clicked() {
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
        ui.weak("暂无 listeningPhases，点击上方「新增听力阶段」或套用听力预设。");
        return changed;
    };

    let len = phases.len();
    let mut swap_pair: Option<(usize, usize)> = None;
    let mut remove_idx: Option<usize> = None;

    for idx in 0..len {
        let phase = &mut phases[idx];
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
                    if ui.small_button("🗑").on_hover_text("删除此阶段").clicked() {
                        remove_idx = Some(idx);
                    }
                    if idx + 1 < len && ui.small_button("⬇").clicked() {
                        swap_pair = Some((idx, idx + 1));
                    }
                    if idx > 0 && ui.small_button("⬆").clicked() {
                        swap_pair = Some((idx - 1, idx));
                    }
                });
            });

            if let Some(obj) = phase.as_object_mut() {
                // Name + type
                ui.horizontal(|ui| {
                    ui.label("名称:");
                    let mut name = obj
                        .get("name")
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
                    egui::ComboBox::from_id_salt(format!("lp_type_{idx}"))
                        .selected_text(&cur_type)
                        .show_ui(ui, |ui| {
                            for t in ["wordPairing", "debut", "main", "dialogue", "fin", "summary"]
                            {
                                if ui.selectable_label(cur_type == t, t).clicked() {
                                    obj.insert("type".to_string(), Value::String(t.to_string()));
                                    changed = true;
                                }
                            }
                        });
                });

                // Audio asset + media picker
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
                        .small_button("📁 选音频")
                        .on_hover_text("选择本地音频并安全拷入 media/audio/")
                        .clicked()
                    {
                        if let Ok(Some(rel)) =
                            pick_course_media_file(course_dir, MediaKind::Audio, Some("audio"))
                        {
                            obj.insert("audioAsset".to_string(), Value::String(rel));
                            changed = true;
                        }
                    }
                    if obj
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .is_empty()
                    {
                        ui.colored_label(WARN_AMBER, "⚠ 缺音频");
                    }
                });

                // Transcript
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

                // Inline phase items editor
                if show_inline_items_editor(ui, obj, format!("lp_{idx}")) {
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
    course_dir: Option<&Path>,
) -> bool {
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
            ui.label(RichText::new("📖 阅读篇章 (readingPassage)").strong().color(BRAND_TEAL));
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

            // Image asset + imageAlt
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
                if ui.small_button("📁 选图").clicked() {
                    if let Ok(Some(rel)) =
                        pick_course_media_file(course_dir, MediaKind::Image, Some("images"))
                    {
                        obj.insert("imageAsset".to_string(), Value::String(rel));
                        changed = true;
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

            // Linked word / expression IDs
            ui.horizontal(|ui| {
                ui.label("关联词 ID (linkedWordIds):");
                let mut lw = obj
                    .get("linkedWordIds")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                if ui
                    .add(
                        TextEdit::singleline(&mut lw)
                            .hint_text("逗号分隔，如 w-merhaba, w-ev")
                            .desired_width(220.0),
                    )
                    .changed()
                {
                    let vec: Vec<Value> = lw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.to_string()))
                        .collect();
                    if vec.is_empty() {
                        obj.remove("linkedWordIds");
                    } else {
                        obj.insert("linkedWordIds".to_string(), Value::Array(vec));
                    }
                    changed = true;
                }

                ui.label("关联表达 ID (linkedExpressionIds):");
                let mut le = obj
                    .get("linkedExpressionIds")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                if ui
                    .add(
                        TextEdit::singleline(&mut le)
                            .hint_text("逗号分隔，如 exp-01")
                            .desired_width(200.0),
                    )
                    .changed()
                {
                    let vec: Vec<Value> = le
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.to_string()))
                        .collect();
                    if vec.is_empty() {
                        obj.remove("linkedExpressionIds");
                    } else {
                        obj.insert("linkedExpressionIds".to_string(), Value::Array(vec));
                    }
                    changed = true;
                }
            });

            // wordFormMap (surface form -> wordId)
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
                            ui.label("→ 词条 ID:");
                            if ui.add(TextEdit::singleline(wid).desired_width(140.0)).changed() {
                                map_changed = true;
                            }
                            if ui.small_button("🗑").clicked() {
                                rm_pair = Some(idx);
                            }
                        });
                    }
                    if let Some(i) = rm_pair {
                        pairs.remove(i);
                        map_changed = true;
                    }
                    if ui.small_button("➕ 新增词形映射").clicked() {
                        pairs.push(("evde".to_string(), "w-ev".to_string()));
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
                if ui.small_button("➕ 新增段落").clicked() {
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

                for idx in 0..len {
                    ui.horizontal(|ui| {
                        ui.label(format!("P{}", idx + 1));
                        let mut text = arr[idx].as_str().unwrap_or("").to_string();
                        if ui
                            .add(
                                TextEdit::multiline(&mut text)
                                    .desired_rows(2)
                                    .desired_width(ui.available_width() - 90.0),
                            )
                            .changed()
                        {
                            arr[idx] = Value::String(text);
                            changed = true;
                        }
                        ui.vertical(|ui| {
                            if idx > 0 && ui.small_button("⬆").clicked() {
                                swap_pair = Some((idx - 1, idx));
                            }
                            if idx + 1 < len && ui.small_button("⬇").clicked() {
                                swap_pair = Some((idx, idx + 1));
                            }
                            if ui.small_button("🗑").clicked() {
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
    if show_stages_overview_blueprint(ui, lesson) {
        changed = true;
    }
    changed
}

fn show_dialogue_blueprint(ui: &mut Ui, lesson: &mut Lesson) -> bool {
    let mut changed = false;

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
            ui.label(RichText::new("💬 情景对话场景 (dialogueScene)").strong().color(BRAND_TEAL));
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

            // Characters
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("角色列表").strong());
                if ui.small_button("➕ 新增角色").clicked() {
                    let chars = obj
                        .entry("characters".to_string())
                        .or_insert_with(|| json!([]));
                    if let Some(arr) = chars.as_array_mut() {
                        arr.push(json!({
                            "id": format!("char{}", arr.len() + 1),
                            "name": format!("角色 {}", arr.len() + 1)
                        }));
                        changed = true;
                    }
                }
            });
            if let Some(chars) = obj.get_mut("characters").and_then(Value::as_array_mut) {
                let mut rm_char = None;
                for (i, ch) in chars.iter_mut().enumerate() {
                    if let Some(co) = ch.as_object_mut() {
                        ui.horizontal(|ui| {
                            let mut cid = co.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                            let mut cname = co.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                            ui.label("ID:");
                            if ui.add(TextEdit::singleline(&mut cid).desired_width(90.0)).changed() {
                                co.insert("id".to_string(), Value::String(cid));
                                changed = true;
                            }
                            ui.label("名:");
                            if ui.add(TextEdit::singleline(&mut cname).desired_width(120.0)).changed() {
                                co.insert("name".to_string(), Value::String(cname));
                                changed = true;
                            }
                            if ui.small_button("🗑").clicked() {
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

            // Turns
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("对话轮次 (turns)").strong());
                if ui.small_button("➕ 新增对白轮次").clicked() {
                    let turns = obj.entry("turns".to_string()).or_insert_with(|| json!([]));
                    if let Some(arr) = turns.as_array_mut() {
                        arr.push(json!({
                            "id": CourseBundle::next_short_id("turn"),
                            "speakerId": "ayse",
                            "text": ""
                        }));
                        changed = true;
                    }
                }
            });
            if let Some(turns) = obj.get_mut("turns").and_then(Value::as_array_mut) {
                let len = turns.len();
                let mut swap_pair = None;
                let mut rm_turn = None;
                for idx in 0..len {
                    if let Some(to) = turns[idx].as_object_mut() {
                        ui.horizontal(|ui| {
                            ui.label(format!("#{}", idx + 1));
                            let mut spk = to.get("speakerId").and_then(Value::as_str).unwrap_or("").to_string();
                            if ui.add(TextEdit::singleline(&mut spk).desired_width(80.0)).changed() {
                                to.insert("speakerId".to_string(), Value::String(spk));
                                changed = true;
                            }
                            if let Some(iid) = to.get("interactionId").and_then(Value::as_str) {
                                ui.colored_label(BRAND_TEAL, format!("🔗 互动题: {iid}"));
                            } else {
                                let mut text = to.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                                if ui.add(TextEdit::singleline(&mut text).desired_width(260.0)).changed() {
                                    to.insert("text".to_string(), Value::String(text));
                                    changed = true;
                                }
                            }
                            if idx > 0 && ui.small_button("⬆").clicked() {
                                swap_pair = Some((idx - 1, idx));
                            }
                            if idx + 1 < len && ui.small_button("⬇").clicked() {
                                swap_pair = Some((idx, idx + 1));
                            }
                            if ui.small_button("🗑").clicked() {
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

    changed
}

fn show_guide_blueprint(ui: &mut Ui, lesson: &mut Lesson) -> bool {
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("📄 导览分页 (pages)").strong());
        if ui.button("➕ 新增分页").clicked() {
            let pages = lesson
                .content
                .entry("pages".to_string())
                .or_insert_with(|| json!([]));
            if let Some(arr) = pages.as_array_mut() {
                arr.push(json!({
                    "id": CourseBundle::next_short_id("pg"),
                    "title": format!("第 {} 页", arr.len() + 1),
                    "body": ""
                }));
                changed = true;
            }
        }
    });
    ui.add_space(6.0);

    let Some(pages) = lesson.content.get_mut("pages").and_then(Value::as_array_mut) else {
        ui.weak("暂无分页，点击「新增分页」开始编辑导览内容。");
        return changed;
    };

    let len = pages.len();
    let mut swap_pair = None;
    let mut rm_idx = None;

    for idx in 0..len {
        if let Some(obj) = pages[idx].as_object_mut() {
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
                        if ui.small_button("🗑").clicked() {
                            rm_idx = Some(idx);
                        }
                        if idx + 1 < len && ui.small_button("⬇").clicked() {
                            swap_pair = Some((idx, idx + 1));
                        }
                        if idx > 0 && ui.small_button("⬆").clicked() {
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
                        .add(TextEdit::singleline(&mut kicker).desired_width(240.0))
                        .changed()
                    {
                        obj.insert("kicker".to_string(), Value::String(kicker));
                        changed = true;
                    }
                });
                let body_key = if obj.contains_key("intro") || !obj.contains_key("body") {
                    "intro"
                } else {
                    "body"
                };
                let mut body = obj
                    .get(body_key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if ui
                    .add(
                        TextEdit::multiline(&mut body)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    obj.insert(body_key.to_string(), Value::String(body));
                    changed = true;
                }

                // Visual editor for all 5 GuideBlock types: text, terms, classification, suffixBuilder, wordOrder
                ui.add_space(4.0);
                if show_guide_blocks_editor(ui, obj, idx) {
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

fn default_guide_block(kind: &str) -> Value {
    match kind {
        "terms" => json!({
            "type": "terms",
            "title": "关键术语",
            "items": [{ "term": "Merhaba", "meaning": "你好", "note": "" }]
        }),
        "classification" => json!({
            "type": "classification",
            "title": "分类练习",
            "prompt": "请将下列词归类",
            "categories": ["前元音", "后元音"],
            "items": [{ "label": "ev", "category": "前元音" }]
        }),
        "suffixBuilder" => json!({
            "type": "suffixBuilder",
            "title": "词缀构造器",
            "stem": "ev",
            "meaning": "家",
            "steps": [{ "suffix": "-ler", "result": "evler", "explanation": "复数" }]
        }),
        "wordOrder" => json!({
            "type": "wordOrder",
            "title": "语序演示",
            "prompt": "土耳其语 SOV 语序",
            "tokens": ["Ben", "Türkçe", "öğreniyorum"],
            "translation": "我在学土耳其语"
        }),
        _ => json!({
            "type": "text",
            "heading": "",
            "text": ""
        }),
    }
}

fn show_guide_blocks_editor(
    ui: &mut Ui,
    page_obj: &mut serde_json::Map<String, Value>,
    page_idx: usize,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("导览内容块 (blocks):").small().strong());
        for (kind, label) in [
            ("text", "+文本"),
            ("terms", "+术语表"),
            ("classification", "+分类"),
            ("suffixBuilder", "+词缀构造"),
            ("wordOrder", "+语序"),
        ] {
            if ui.small_button(label).clicked() {
                let blocks = page_obj
                    .entry("blocks".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(arr) = blocks.as_array_mut() {
                    arr.push(default_guide_block(kind));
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

    for b_idx in 0..len {
        let Some(bo) = blocks[b_idx].as_object_mut() else {
            continue;
        };
        let btype = bo
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("text")
            .to_string();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_TEAL, format!("Block #{} [{}]", b_idx + 1, btype));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("🗑").clicked() {
                        rm_idx = Some(b_idx);
                    }
                    if b_idx + 1 < len && ui.small_button("⬇").clicked() {
                        swap_pair = Some((b_idx, b_idx + 1));
                    }
                    if b_idx > 0 && ui.small_button("⬆").clicked() {
                        swap_pair = Some((b_idx - 1, b_idx));
                    }
                });
            });

            match btype.as_str() {
                "text" => {
                    let mut heading = bo.get("heading").and_then(Value::as_str).unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label("小标题:");
                        if ui.add(TextEdit::singleline(&mut heading).desired_width(240.0)).changed() {
                            bo.insert("heading".to_string(), Value::String(heading));
                            changed = true;
                        }
                    });
                    let mut text = bo
                        .get("text")
                        .or_else(|| bo.get("body"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::multiline(&mut text).desired_rows(2).desired_width(f32::INFINITY))
                        .changed()
                    {
                        bo.insert("text".to_string(), Value::String(text));
                        changed = true;
                    }
                }
                "terms" => {
                    let mut title = bo.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label("标题:");
                        if ui.add(TextEdit::singleline(&mut title).desired_width(200.0)).changed() {
                            bo.insert("title".to_string(), Value::String(title));
                            changed = true;
                        }
                        if ui.small_button("+ 词条").clicked() {
                            let arr = bo.entry("items".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({ "term": "", "meaning": "", "note": "" }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(items) = bo.get_mut("items").and_then(Value::as_array_mut) {
                        let mut rm = None;
                        for (i, it) in items.iter_mut().enumerate() {
                            if let Some(io) = it.as_object_mut() {
                                ui.horizontal(|ui| {
                                    let mut t = io.get("term").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut m = io.get("meaning").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut n = io.get("note").and_then(Value::as_str).unwrap_or("").to_string();
                                    if ui.add(TextEdit::singleline(&mut t).hint_text("术语").desired_width(120.0)).changed() {
                                        io.insert("term".to_string(), Value::String(t));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut m).hint_text("释义").desired_width(140.0)).changed() {
                                        io.insert("meaning".to_string(), Value::String(m));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut n).hint_text("备注").desired_width(140.0)).changed() {
                                        io.insert("note".to_string(), Value::String(n));
                                        changed = true;
                                    }
                                    if ui.small_button("🗑").clicked() {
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
                    let mut prompt = bo.get("prompt").and_then(Value::as_str).unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label("提示:");
                        if ui.add(TextEdit::singleline(&mut prompt).desired_width(260.0)).changed() {
                            bo.insert("prompt".to_string(), Value::String(prompt));
                            changed = true;
                        }
                    });
                    let mut cats = bo
                        .get("categories")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label("类别 (逗号分隔):");
                        if ui.add(TextEdit::singleline(&mut cats).desired_width(260.0)).changed() {
                            let vec: Vec<Value> = cats
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|s| Value::String(s.to_string()))
                                .collect();
                            bo.insert("categories".to_string(), Value::Array(vec));
                            changed = true;
                        }
                        if ui.small_button("+ 分类项").clicked() {
                            let arr = bo.entry("items".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({ "label": "", "category": "" }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(items) = bo.get_mut("items").and_then(Value::as_array_mut) {
                        let mut rm = None;
                        for (i, it) in items.iter_mut().enumerate() {
                            if let Some(io) = it.as_object_mut() {
                                ui.horizontal(|ui| {
                                    let mut l = io.get("label").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut c = io.get("category").and_then(Value::as_str).unwrap_or("").to_string();
                                    if ui.add(TextEdit::singleline(&mut l).hint_text("词/项").desired_width(140.0)).changed() {
                                        io.insert("label".to_string(), Value::String(l));
                                        changed = true;
                                    }
                                    ui.label("→");
                                    if ui.add(TextEdit::singleline(&mut c).hint_text("所属类别").desired_width(140.0)).changed() {
                                        io.insert("category".to_string(), Value::String(c));
                                        changed = true;
                                    }
                                    if ui.small_button("🗑").clicked() {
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
                "suffixBuilder" => {
                    let mut stem = bo.get("stem").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut meaning = bo.get("meaning").and_then(Value::as_str).unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label("词干:");
                        if ui.add(TextEdit::singleline(&mut stem).desired_width(110.0)).changed() {
                            bo.insert("stem".to_string(), Value::String(stem));
                            changed = true;
                        }
                        ui.label("词义:");
                        if ui.add(TextEdit::singleline(&mut meaning).desired_width(140.0)).changed() {
                            bo.insert("meaning".to_string(), Value::String(meaning));
                            changed = true;
                        }
                        if ui.small_button("+ 步进").clicked() {
                            let arr = bo.entry("steps".to_string()).or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(json!({ "suffix": "", "result": "", "explanation": "" }));
                                changed = true;
                            }
                        }
                    });
                    if let Some(steps) = bo.get_mut("steps").and_then(Value::as_array_mut) {
                        let mut rm = None;
                        for (i, st) in steps.iter_mut().enumerate() {
                            if let Some(so) = st.as_object_mut() {
                                ui.horizontal(|ui| {
                                    let mut suf = so.get("suffix").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut res = so.get("result").and_then(Value::as_str).unwrap_or("").to_string();
                                    let mut exp = so.get("explanation").and_then(Value::as_str).unwrap_or("").to_string();
                                    if ui.add(TextEdit::singleline(&mut suf).hint_text("词缀").desired_width(80.0)).changed() {
                                        so.insert("suffix".to_string(), Value::String(suf));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut res).hint_text("结果").desired_width(110.0)).changed() {
                                        so.insert("result".to_string(), Value::String(res));
                                        changed = true;
                                    }
                                    if ui.add(TextEdit::singleline(&mut exp).hint_text("讲解").desired_width(160.0)).changed() {
                                        so.insert("explanation".to_string(), Value::String(exp));
                                        changed = true;
                                    }
                                    if ui.small_button("🗑").clicked() {
                                        rm = Some(i);
                                    }
                                });
                            }
                        }
                        if let Some(i) = rm {
                            steps.remove(i);
                            changed = true;
                        }
                    }
                }
                "wordOrder" => {
                    let mut prompt = bo.get("prompt").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut translation = bo.get("translation").and_then(Value::as_str).unwrap_or("").to_string();
                    let mut tokens = bo
                        .get("tokens")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" | "))
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label("提示:");
                        if ui.add(TextEdit::singleline(&mut prompt).desired_width(220.0)).changed() {
                            bo.insert("prompt".to_string(), Value::String(prompt));
                            changed = true;
                        }
                        ui.label("译文:");
                        if ui.add(TextEdit::singleline(&mut translation).desired_width(200.0)).changed() {
                            bo.insert("translation".to_string(), Value::String(translation));
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("词块 (用 | 分隔):");
                        if ui.add(TextEdit::singleline(&mut tokens).desired_width(340.0)).changed() {
                            let vec: Vec<Value> = tokens
                                .split('|')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|s| Value::String(s.to_string()))
                                .collect();
                            bo.insert("tokens".to_string(), Value::Array(vec));
                            changed = true;
                        }
                    });
                }
                _ => {
                    let _ = page_idx;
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
) -> bool {
    let mut changed = false;
    let count = container
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    egui::CollapsingHeader::new(format!("📋 内联题项编辑 ({count} 题)"))
        .id_salt(format!("inline_items_{salt}"))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for it in [
                    InteractionType::MultipleChoice,
                    InteractionType::FillBlank,
                    InteractionType::ListenAndPick,
                    InteractionType::ReadingMcq,
                    InteractionType::ShowWord,
                ] {
                    if ui.small_button(format!("+ {}", it.label())).clicked() {
                        let arr = container
                            .entry("items".to_string())
                            .or_insert_with(|| json!([]));
                        if let Some(a) = arr.as_array_mut() {
                            a.push(it.default_item_json());
                            changed = true;
                        }
                    }
                }
            });

            if let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) {
                let len = items.len();
                let mut swap_pair = None;
                let mut rm_idx = None;
                for idx in 0..len {
                    if let Some(io) = items[idx].as_object_mut() {
                        let rt = io
                            .get("runtimeType")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_string();
                        let label = InteractionType::from_str_opt(&rt)
                            .map(|t| t.label())
                            .unwrap_or(rt.as_str());
                        ui.horizontal(|ui| {
                            ui.colored_label(BRAND_TEAL, format!("#{} [{}]", idx + 1, label));
                            let field_key = if io.contains_key("prompt") {
                                "prompt"
                            } else if io.contains_key("question") {
                                "question"
                            } else if io.contains_key("sentence") {
                                "sentence"
                            } else if io.contains_key("wordId") {
                                "wordId"
                            } else {
                                "prompt"
                            };
                            let mut val = io
                                .get(field_key)
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if ui
                                .add(
                                    TextEdit::singleline(&mut val)
                                        .hint_text(field_key)
                                        .desired_width(260.0),
                                )
                                .changed()
                            {
                                io.insert(field_key.to_string(), Value::String(val));
                                changed = true;
                            }
                            if idx > 0 && ui.small_button("⬆").clicked() {
                                swap_pair = Some((idx - 1, idx));
                            }
                            if idx + 1 < len && ui.small_button("⬇").clicked() {
                                swap_pair = Some((idx, idx + 1));
                            }
                            if ui.small_button("🗑").clicked() {
                                rm_idx = Some(idx);
                            }
                        });
                    }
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

fn show_stages_overview_blueprint(ui: &mut Ui, lesson: &mut Lesson) -> bool {
    let mut changed = false;
    let container_key = if lesson.content.contains_key("subLessons") {
        "subLessons"
    } else {
        "stages"
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("🧩 阶段结构 ({container_key})")).strong());
        if ui.small_button("➕ 新增容器").clicked() {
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
    });

    if let Some(list) = lesson
        .content
        .get_mut(container_key)
        .and_then(Value::as_array_mut)
    {
        let len = list.len();
        let mut swap_pair = None;
        for idx in 0..len {
            let name = list[idx]
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("(未命名)")
                .to_string();
            let id = list[idx]
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let count = list[idx]
                .get("items")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_else(|| {
                    list[idx]
                        .get("stages")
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
                if idx > 0 && ui.small_button("⬆").clicked() {
                    swap_pair = Some((idx - 1, idx));
                }
                if idx + 1 < len && ui.small_button("⬇").clicked() {
                    swap_pair = Some((idx, idx + 1));
                }
            });
            if let Some(obj) = list[idx].as_object_mut() {
                if obj.contains_key("items") || container_key == "stages" {
                    if show_inline_items_editor(ui, obj, format!("st_{idx}")) {
                        changed = true;
                    }
                } else if let Some(sub_stages) = obj.get_mut("stages").and_then(Value::as_array_mut) {
                    for (si, st) in sub_stages.iter_mut().enumerate() {
                        if let Some(so) = st.as_object_mut() {
                            if show_inline_items_editor(ui, so, format!("sl_{idx}_{si}")) {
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
