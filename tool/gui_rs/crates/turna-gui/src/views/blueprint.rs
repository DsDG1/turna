//! Visual Blueprint Editor for functional lesson templates:
//! `listening`, `reading`, `dialogue`, `guide` (plus fallback summary for others).
//!
//! Mirrors `tool/gui/src/widgets/lesson_blueprint.py`, `guide_editor.py`,
//! and `reading_passage_panel.py`.

use egui::{Color32, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use turna_course_core::{CourseBundle, Lesson, TemplateType};

use crate::theme::{BRAND_TEAL, WARN_AMBER};

/// Render the visual blueprint for `lesson`. Returns `true` if `lesson.content` was mutated.
/// Caller should push Undo before mutating (or we pass a `dirty` callback).
pub fn show_lesson_blueprint(ui: &mut Ui, lesson: &mut Lesson) -> bool {
    let tpl = lesson.template_type();
    ui.horizontal(|ui| {
        let [r, g, b] = tpl.badge_rgb();
        ui.colored_label(
            Color32::from_rgb(r, g, b),
            RichText::new(format!("🎨 {} 蓝图", tpl.label())).strong(),
        );
        ui.weak("可视化编排阶段、段落、轮次与页面顺序；详细题项字段可切至「高级编辑」。");
    });
    ui.separator();

    ScrollArea::vertical()
        .id_salt("blueprint_scroll")
        .show(ui, |ui| match tpl {
            TemplateType::Listening => show_listening_blueprint(ui, lesson),
            TemplateType::Reading => show_reading_blueprint(ui, lesson),
            TemplateType::Dialogue => show_dialogue_blueprint(ui, lesson),
            TemplateType::Guide => show_guide_blueprint(ui, lesson),
            _ => show_stages_overview_blueprint(ui, lesson),
        })
        .inner
}

fn show_listening_blueprint(ui: &mut Ui, lesson: &mut Lesson) -> bool {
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

                // Audio asset + ambient
                ui.horizontal(|ui| {
                    ui.label("音频路径 (audioAsset):");
                    let mut audio = obj
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if ui
                        .add(TextEdit::singleline(&mut audio).desired_width(260.0))
                        .changed()
                    {
                        obj.insert("audioAsset".to_string(), Value::String(audio));
                        changed = true;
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

fn show_reading_blueprint(ui: &mut Ui, lesson: &mut Lesson) -> bool {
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
                    .add(TextEdit::singleline(&mut title).desired_width(280.0))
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
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    obj.insert(body_key.to_string(), Value::String(body));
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
        }
        if let Some((a, b)) = swap_pair {
            list.swap(a, b);
            changed = true;
        }
    }
    changed
}
