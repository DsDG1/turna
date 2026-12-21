//! Large-course headless performance benchmark suite (`cargo test --release -p turna-gui perf_bench -- --ignored --nocapture`).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use egui::Context;
use serde_json::{json, Map, Value};
use turna_ai::{PlannedSection, PlannedWord};
use turna_course_core::{
    audit_course_summary, write_files_to_dir, CourseBundle, CourseIndex, CourseStore,
    ExpressionEntry, GrammarPoint, Lesson, NativeCourseValidator, OverviewStats, Section,
    SectionShell, TemplateType, Unit, VocabEntry,
};
use turna_media::AudioManifestEntry;

use super::TurnaEditorApp;
use crate::dialogs::manifest::ManifestTab;
use crate::settings::AppSettings;
use crate::theme::{apply_theme_with_density, ThemeMode};
use crate::views::editor::LessonTab;
use crate::views::resources::ResourceTab;
use crate::views::teacher::TeacherSubMode;
use crate::views::SelectedNode;
use crate::workspace::{Pane, WorkspacePreset};

/// Build a realistic large course:
/// - 12 sections (A1..C2)
/// - 6 units per section (72 units)
/// - 8 lessons per unit (576 lessons, all template types)
/// - ~16 items per lesson (~9,000+ interaction items)
/// - 1,500 vocab, 400 expressions, 120 grammar points
pub fn build_large_course_bundle() -> CourseBundle {
    let levels = [
        "A1", "A1", "A2", "A2", "B1", "B1", "B2", "B2", "C1", "C1", "C2", "C2",
    ];
    let pos_tags = [
        "noun",
        "verb",
        "adjective",
        "adverb",
        "pronoun",
        "interjection",
    ];

    let mut vocab = Vec::with_capacity(1500);
    for i in 0..1500 {
        let mut extra = BTreeMap::new();
        extra.insert("pos".to_string(), json!(pos_tags[i % pos_tags.len()]));
        if i % 3 == 0 {
            extra.insert(
                "audioAsset".to_string(),
                json!(format!("media/audio/w_{i:04}.mp3")),
            );
        }
        vocab.push(VocabEntry {
            id: format!("w_{i:04}"),
            term: format!("kelime{i}"),
            translation: format!("词条释义 {i}"),
            pronunciation: Some(format!("ke-li-me-{i}")),
            level: Some(levels[i % levels.len()].to_string()),
            tags: vec!["core".to_string(), format!("unit{}", i % 10)],
            extra,
        });
    }

    let mut expressions = Vec::with_capacity(400);
    for i in 0..400 {
        let mut extra = BTreeMap::new();
        if i % 2 == 0 {
            extra.insert(
                "audioAsset".to_string(),
                json!(format!("media/audio/e_{i:04}.mp3")),
            );
        }
        expressions.push(ExpressionEntry {
            id: format!("e_{i:04}"),
            term: format!("ifade ornegi {i}"),
            translation: format!("常用表达 {i}"),
            pronunciation: None,
            level: Some(levels[i % levels.len()].to_string()),
            tags: vec!["dialogue".to_string()],
            extra,
        });
    }

    let mut grammar_points = Vec::with_capacity(120);
    for i in 0..120 {
        grammar_points.push(GrammarPoint {
            id: format!("g_{i:03}"),
            title: format!("语法点 {i}: 后缀与格变化"),
            explanation: format!("系统掌握第 {i} 号语法规则与句型转换"),
            level: Some(levels[i % levels.len()].to_string()),
            practice_items: vec![json!({
                "id": format!("gp_mc_{i}"),
                "runtimeType": "multipleChoice",
                "prompt": format!("选择第 {i} 语法的正确形式"),
                "options": ["evde", "evden", "eve", "evin"],
                "correctIndex": 0
            })],
            ..Default::default()
        });
    }

    let templates = [
        TemplateType::Intro,
        TemplateType::Practice,
        TemplateType::Listening,
        TemplateType::Reading,
        TemplateType::Dialogue,
        TemplateType::Guide,
        TemplateType::Review,
        TemplateType::Mastery,
    ];

    let mut shells = Vec::with_capacity(12);
    let mut sections = Vec::with_capacity(12);
    let mut global_lesson_idx = 0usize;

    for (s_idx, level_str) in levels.iter().enumerate() {
        let sid = format!("section{}", s_idx + 1);
        let level = level_str.to_string();
        let mut units = Vec::with_capacity(6);

        for u_idx in 0..6 {
            let uid = format!("{sid}-u{}", u_idx + 1);
            let mut lessons = Vec::with_capacity(8);

            for l_idx in 0..8 {
                let lid = format!("{uid}-l{}", l_idx + 1);
                let tpl = templates[l_idx % templates.len()];
                let base_w = (global_lesson_idx * 4) % 1480;
                let g_id = format!("g_{:03}", global_lesson_idx % 120);
                let content = make_lesson_content(tpl, global_lesson_idx, base_w, &g_id);

                lessons.push(Lesson {
                    id: lid,
                    name: format!(
                        "第{}课 · {} ({})",
                        l_idx + 1,
                        tpl.label(),
                        global_lesson_idx
                    ),
                    description: format!("大课程基准测试课时 #{global_lesson_idx}"),
                    lesson_type: Some("standard".to_string()),
                    template: Some(tpl.as_str().to_string()),
                    prerequisite_lesson_ids: if l_idx > 0 {
                        vec![format!("{uid}-l{l_idx}")]
                    } else {
                        Vec::new()
                    },
                    content,
                    extra: BTreeMap::new(),
                });
                global_lesson_idx += 1;
            }

            units.push(Unit {
                id: uid,
                name: format!("单元 {} · 主题场景 {}", u_idx + 1, s_idx * 6 + u_idx + 1),
                description: "单元测试描述".to_string(),
                prerequisite_unit_ids: if u_idx > 0 {
                    Some(vec![format!("{sid}-u{u_idx}")])
                } else {
                    Some(Vec::new())
                },
                lessons,
                extra: BTreeMap::new(),
            });
        }

        shells.push(SectionShell {
            id: sid.clone(),
            name: format!("第 {} 章 · {level} 综合课程", s_idx + 1),
            description: format!("章节 {s_idx} 描述"),
            level: Some(level.clone()),
            prerequisite_section_ids: if s_idx > 0 {
                Some(vec![format!("section{s_idx}")])
            } else {
                Some(Vec::new())
            },
            file: format!("sections/{sid}.json"),
            extra: BTreeMap::new(),
        });

        sections.push(Section {
            id: sid,
            name: format!("第 {} 章 · {level} 综合课程", s_idx + 1),
            description: format!("章节 {s_idx} 描述"),
            level: Some(level),
            prerequisite_section_ids: if s_idx > 0 {
                Some(vec![format!("section{s_idx}")])
            } else {
                Some(Vec::new())
            },
            units,
            extra: BTreeMap::new(),
        });
    }

    let mut index_extra = BTreeMap::new();
    index_extra.insert("title".to_string(), json!("Large Benchmark Course"));

    CourseBundle {
        index: CourseIndex {
            version: 3,
            language: "tr".to_string(),
            sections: shells,
            extra: index_extra,
        },
        sections,
        vocab,
        expressions,
        grammar_points,
        vocab_version: 1,
        expressions_version: 1,
        grammar_version: Some(1),
        vocab_extra: BTreeMap::new(),
        expressions_extra: BTreeMap::new(),
        grammar_extra: BTreeMap::new(),
    }
}

fn make_lesson_content(
    tpl: TemplateType,
    seed: usize,
    base_w: usize,
    g_id: &str,
) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("linkedGrammarPointIds".to_string(), json!([g_id]));

    let make_items = |prefix: &str, count: usize| -> Vec<Value> {
        let mut items = Vec::with_capacity(count);
        for k in 0..count {
            let wid = format!("w_{:04}", (base_w + k) % 1500);
            let item = match k % 5 {
                0 => json!({
                    "id": format!("{prefix}_sw_{k}"),
                    "runtimeType": "showWord",
                    "wordId": wid
                }),
                1 => json!({
                    "id": format!("{prefix}_mc_{k}"),
                    "runtimeType": "multipleChoice",
                    "prompt": format!("Bugun kelime{} ile okula gidiyorum. ({})", (base_w + k) % 1500, k),
                    "options": [
                        format!("kelime{} gidiyor", (base_w + k) % 1500),
                        format!("kelime{} geliyor", (base_w + k + 1) % 1500),
                        format!("kelime{} bakiyor", (base_w + k + 2) % 1500),
                        format!("kelime{} okuyor", (base_w + k + 3) % 1500)
                    ],
                    "correctIndex": k % 4,
                    "wordId": wid,
                    "grammarPointId": g_id
                }),
                2 => json!({
                    "id": format!("{prefix}_fb_{k}"),
                    "runtimeType": "fillBlank",
                    "sentence": format!("Ben her gun ___ okuyorum. (提示 {k})"),
                    "answer": format!("kelime{}", (base_w + k) % 1500),
                    "choices": [
                        format!("kelime{}", (base_w + k) % 1500),
                        format!("kelime{}", (base_w + k + 1) % 1500),
                        format!("kelime{}", (base_w + k + 2) % 1500)
                    ],
                    "wordId": wid
                }),
                3 => json!({
                    "id": format!("{prefix}_tr_{k}"),
                    "runtimeType": "translateSentence",
                    "source": format!("我每天学习词条 {k}"),
                    "expected": format!("Ben her gun kelime{} ogreniyorum.", (base_w + k) % 1500),
                    "acceptedAnswers": [format!("Ben her gun kelime{} ogreniyorum", (base_w + k) % 1500)],
                    "wordId": wid
                }),
                _ => json!({
                    "id": format!("{prefix}_lp_{k}"),
                    "runtimeType": "listenAndPick",
                    "audioAsset": format!("media/audio/l_{seed}_{k}.mp3"),
                    "prompt": "听录音选择你听到的句子",
                    "options": [
                        format!("kelime{} guzel", (base_w + k) % 1500),
                        format!("kelime{} buyuk", (base_w + k + 1) % 1500),
                        format!("kelime{} kucuk", (base_w + k + 2) % 1500)
                    ],
                    "correctIndex": 0,
                    "wordId": wid
                }),
            };
            items.push(item);
        }
        items
    };

    match tpl {
        TemplateType::Intro | TemplateType::Practice => {
            map.insert(
                "subLessons".to_string(),
                json!([
                    {
                        "id": format!("sl_{seed}_1"),
                        "name": "教学环节 1",
                        "stages": [
                            { "id": format!("st_{seed}_1"), "name": "导入与辨析", "items": make_items(&format!("i{seed}_a"), 8) },
                            { "id": format!("st_{seed}_2"), "name": "造句与产出", "items": make_items(&format!("i{seed}_b"), 8) }
                        ]
                    }
                ]),
            );
        }
        TemplateType::Listening => {
            map.insert(
                "listeningPhases".to_string(),
                json!([
                    {
                        "id": format!("lp_{seed}_1"),
                        "name": "情景听力对话",
                        "type": "dialogue",
                        "audioAsset": format!("media/audio/dlg_{seed}.mp3"),
                        "transcript": format!("Merhaba! Bugun kelime{} ve kelime{} hakkinda konusuyoruz.", base_w, base_w + 1),
                        "items": make_items(&format!("ls{seed}"), 12)
                    },
                    {
                        "id": format!("lp_{seed}_2"),
                        "name": "全文回听总结",
                        "type": "summary",
                        "audioAsset": format!("media/audio/sum_{seed}.mp3"),
                        "transcript": format!("Ozet olarak kelime{} cok onemli.", base_w)
                    }
                ]),
            );
        }
        TemplateType::Reading => {
            map.insert(
                "readingPassage".to_string(),
                json!({
                    "title": format!("短文阅读 #{seed}"),
                    "paragraphs": [
                        format!("Bugun hava cok guzel. Ben kelime{} ile parka gidiyorum.", base_w),
                        format!("Orada arkadasimla kelime{} hakkinda konustuk ve kahve ictik.", base_w + 1)
                    ],
                    "linkedWordIds": [format!("w_{:04}", base_w % 1500), format!("w_{:04}", (base_w + 1) % 1500)]
                }),
            );
            map.insert(
                "stages".to_string(),
                json!([
                    { "id": format!("rst_{seed}"), "name": "阅读理解", "items": make_items(&format!("rd{seed}"), 12) }
                ]),
            );
        }
        TemplateType::Dialogue => {
            let items = make_items(&format!("dg{seed}"), 10);
            let iid0 = items[1]["id"].as_str().unwrap_or("").to_string();
            map.insert(
                "dialogueScene".to_string(),
                json!({
                    "id": format!("sc_{seed}"),
                    "title": format!("日常情景对话 #{seed}"),
                    "turns": [
                        { "id": format!("t_{seed}_1"), "speaker": "Ayse", "text": format!("Merhaba, kelime{} var mi?", base_w), "translation": "你好，有这个吗？" },
                        { "id": format!("t_{seed}_2"), "speaker": "Ali", "text": format!("Evet, kelime{} burada!", base_w), "translation": "是的，在这里！", "interactionId": iid0 }
                    ]
                }),
            );
            map.insert(
                "stages".to_string(),
                json!([
                    { "id": format!("dst_{seed}"), "name": "对话练习", "items": items }
                ]),
            );
        }
        TemplateType::Guide => {
            map.insert(
                "pages".to_string(),
                json!([
                    {
                        "id": format!("pg_{seed}_1"),
                        "title": format!("导览页 1 · {seed}"),
                        "kicker": "核心概念",
                        "intro": "快速理解本课语法结构。",
                        "blocks": [
                            { "id": format!("b_{seed}_1"), "runtimeType": "text", "title": "规则说明", "body": "元音和谐遵循前元音/后元音对应原则。" },
                            { "id": format!("b_{seed}_2"), "runtimeType": "terms", "title": "关键示例", "items": [
                                { "text": format!("kelime{base_w}"), "translation": "示例词 1" },
                                { "text": format!("kelime{}", base_w + 1), "translation": "示例词 2" }
                            ] }
                        ]
                    },
                    {
                        "id": format!("pg_{seed}_2"),
                        "title": format!("导览页 2 · {seed}"),
                        "kicker": "规律归纳",
                        "intro": "进阶对比。",
                        "blocks": [
                            { "id": format!("b_{seed}_3"), "runtimeType": "text", "title": "常见误区", "body": "注意清辅音同化变化。" }
                        ]
                    }
                ]),
            );
        }
        TemplateType::Review | TemplateType::Mastery | TemplateType::Legacy => {
            if tpl == TemplateType::Review {
                map.insert(
                    "reviewPolicy".to_string(),
                    json!({ "minItems": 10, "maxItems": 15, "typeWeights": { "multipleChoice": 1.0, "fillBlank": 1.2 } }),
                );
            }
            map.insert(
                "stages".to_string(),
                json!([
                    { "id": format!("mst_{seed}"), "name": "综合闯关", "items": make_items(&format!("ms{seed}"), 16) }
                ]),
            );
        }
    }

    map
}

fn make_headless_ctx() -> Context {
    let ctx = Context::default();
    egui_extras::install_image_loaders(&ctx);
    apply_theme_with_density(&ctx, ThemeMode::Dark, false);
    ctx
}

fn measure_frames(ctx: &Context, app: &mut TurnaEditorApp, warmup: usize, frames: usize) -> f64 {
    let raw = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        ..Default::default()
    };
    for _ in 0..warmup {
        let mut out = ctx.run_ui(raw(), |ui| app.render_frame(ui));
        out.textures_delta.clear();
    }
    let t0 = Instant::now();
    for _ in 0..frames {
        let mut out = ctx.run_ui(raw(), |ui| app.render_frame(ui));
        out.textures_delta.clear();
    }
    t0.elapsed().as_secs_f64() * 1000.0 / frames as f64
}

fn measure_frames_pointer_move(
    ctx: &Context,
    app: &mut TurnaEditorApp,
    warmup: usize,
    frames: usize,
) -> f64 {
    let make_raw = |step: usize| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(step as f64 / 144.0),
        events: vec![egui::Event::PointerMoved(egui::pos2(
            160.0 + ((step as f32 * 41.0) % 1120.0),
            110.0 + ((step as f32 * 29.0) % 680.0),
        ))],
        ..Default::default()
    };
    for i in 0..warmup {
        let mut out = ctx.run_ui(make_raw(i), |ui| app.render_frame(ui));
        out.textures_delta.clear();
    }
    let t0 = Instant::now();
    for i in 0..frames {
        let mut out = ctx.run_ui(make_raw(warmup + i), |ui| app.render_frame(ui));
        out.textures_delta.clear();
    }
    t0.elapsed().as_secs_f64() * 1000.0 / frames as f64
}

fn make_gradable_items(prefix: &str, count: usize, base_w: usize, g_id: &str) -> Vec<Value> {
    let mut items = Vec::with_capacity(count);
    for k in 0..count {
        let wid = format!("w_{:04}", (base_w + k) % 1500);
        let item = match k % 4 {
            0 => json!({
                "id": format!("{prefix}_mc_{k}"),
                "runtimeType": "multipleChoice",
                "prompt": format!("Bugun kelime{} ile okula gidiyorum. ({})", (base_w + k) % 1500, k),
                "options": [
                    format!("kelime{} gidiyor", (base_w + k) % 1500),
                    format!("kelime{} geliyor", (base_w + k + 1) % 1500),
                    format!("kelime{} bakiyor", (base_w + k + 2) % 1500),
                    format!("kelime{} okuyor", (base_w + k + 3) % 1500)
                ],
                "correctIndex": k % 4,
                "wordId": wid,
                "grammarPointId": g_id
            }),
            1 => json!({
                "id": format!("{prefix}_fb_{k}"),
                "runtimeType": "fillBlank",
                "sentence": format!("Ben her gun ___ okuyorum. (提示 {k})"),
                "answer": format!("kelime{}", (base_w + k) % 1500),
                "choices": [
                    format!("kelime{}", (base_w + k) % 1500),
                    format!("kelime{}", (base_w + k + 1) % 1500),
                    format!("kelime{}", (base_w + k + 2) % 1500)
                ],
                "wordId": wid
            }),
            2 => json!({
                "id": format!("{prefix}_tr_{k}"),
                "runtimeType": "translateSentence",
                "source": format!("我每天学习词条 {k}"),
                "expected": format!("Ben her gun kelime{} ogreniyorum.", (base_w + k) % 1500),
                "acceptedAnswers": [format!("Ben her gun kelime{} ogreniyorum", (base_w + k) % 1500)],
                "wordId": wid
            }),
            _ => json!({
                "id": format!("{prefix}_lp_{k}"),
                "runtimeType": "listenAndPick",
                "audioAsset": format!("media/audio/{prefix}_{k}.mp3"),
                "prompt": "听录音选择你听到的句子",
                "options": [
                    format!("kelime{} guzel", (base_w + k) % 1500),
                    format!("kelime{} buyuk", (base_w + k + 1) % 1500),
                    format!("kelime{} kucuk", (base_w + k + 2) % 1500)
                ],
                "correctIndex": 0,
                "wordId": wid
            }),
        };
        items.push(item);
    }
    items
}

/// Build a schema-valid 12-section large course (0 validation errors) for benchmarking
/// `validate_and_lint_bundle` and incremental 1-lesson `do_save()` without altering
/// `build_large_course_bundle()` baseline numbers.
fn build_valid_large_course_bundle() -> CourseBundle {
    let mut bundle = build_large_course_bundle();
    let mut global_idx = 0usize;
    for sec in &mut bundle.sections {
        for unit in &mut sec.units {
            for lesson in &mut unit.lessons {
                let base_w = (global_idx * 4) % 1480;
                let g_id = format!("g_{:03}", global_idx % 120);
                match lesson.template.as_deref() {
                    Some("dialogue") => {
                        let items =
                            make_gradable_items(&format!("vdg{global_idx}"), 4, base_w, &g_id);
                        let mut turns = Vec::with_capacity(items.len() * 2);
                        for (k, item) in items.iter().enumerate() {
                            let iid = item["id"].as_str().unwrap_or("").to_string();
                            turns.push(json!({
                                "id": format!("vt_{global_idx}_a_{k}"),
                                "speakerId": "ayse",
                                "text": format!("Merhaba, kelime{} var mi? ({k})", (base_w + k) % 1500),
                                "translation": "你好，有这个吗？"
                            }));
                            turns.push(json!({
                                "id": format!("vt_{global_idx}_b_{k}"),
                                "speakerId": "ali",
                                "interactionId": iid
                            }));
                        }
                        lesson.content.insert(
                            "dialogueScene".to_string(),
                            json!({
                                "id": format!("vsc_{global_idx}"),
                                "title": format!("日常情景对话 #{global_idx}"),
                                "characters": [
                                    { "id": "ayse", "name": "Ayse" },
                                    { "id": "ali", "name": "Ali" }
                                ],
                                "turns": turns
                            }),
                        );
                        lesson.content.insert(
                            "stages".to_string(),
                            json!([
                                { "id": format!("vdst_{global_idx}"), "name": "对话练习", "items": items }
                            ]),
                        );
                    }
                    Some("review") => {
                        let items =
                            make_gradable_items(&format!("vrv{global_idx}"), 16, base_w, &g_id);
                        lesson.content.insert(
                            "reviewPolicy".to_string(),
                            json!({
                                "minItems": 10,
                                "maxItems": 15,
                                "typeWeights": { "multipleChoice": 1.0, "fillBlank": 1.2 }
                            }),
                        );
                        lesson.content.insert(
                            "stages".to_string(),
                            json!([
                                { "id": format!("vrst_{global_idx}"), "name": "综合复习", "items": items }
                            ]),
                        );
                    }
                    _ => {}
                }
                global_idx += 1;
            }
        }
    }
    bundle
}

fn write_large_course_to(dir: &Path) -> CourseBundle {
    let bundle = build_large_course_bundle();
    write_files_to_dir(&bundle, dir).expect("write large course");
    bundle
}

#[derive(Default)]
struct PerfSamples {
    ms_author_form: f64,
    ms_blueprint: f64,
    ms_overview: f64,
    ms_res_vocab: f64,
    ms_teacher_inline: f64,
    ms_teacher_vocab: f64,
    ms_palette: f64,
    ms_typing: f64,
    ms_ptr_author: f64,
    ms_ptr_res: f64,
    ms_health: f64,
    ms_manifest_audio: f64,
    ms_course_plan: f64,
}

struct PerfSuite {
    tmp: tempfile::TempDir,
    course_dir: std::path::PathBuf,
    data_root: std::path::PathBuf,
    samples: PerfSamples,
}

fn perf_setup_large_course() -> PerfSuite {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = tmp.path().join("large-course");
    let data_root = tmp.path().join("appdata");

    let t_gen = Instant::now();
    let bundle = write_large_course_to(&course_dir);
    let total_lessons: usize = bundle
        .sections
        .iter()
        .flat_map(|s| &s.units)
        .map(|u| u.lessons.len())
        .sum();
    let total_items: usize = bundle
        .sections
        .iter()
        .flat_map(|s| &s.units)
        .flat_map(|u| &u.lessons)
        .map(Lesson::item_count)
        .sum();
    println!(
        "\n=== LARGE COURSE BENCHMARK ({} sections, {} lessons, {} items, {} vocab, {} expr, {} grammar) [setup {:.1}ms] ===",
        bundle.sections.len(),
        total_lessons,
        total_items,
        bundle.vocab.len(),
        bundle.expressions.len(),
        bundle.grammar_points.len(),
        t_gen.elapsed().as_secs_f64() * 1000.0
    );
    PerfSuite {
        tmp,
        course_dir,
        data_root,
        samples: PerfSamples::default(),
    }
}

fn perf_bench_core_microbenchmarks(course_dir: &Path) -> NativeCourseValidator {
    // 1. Core microbenchmarks
    let t0 = Instant::now();
    let mut store = CourseStore::new();
    store.load(course_dir).expect("load");
    println!(
        "[CORE] CourseStore::load:             {:8.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );

    let t0 = Instant::now();
    let mut dirty_acc = false;
    for _ in 0..200 {
        dirty_acc ^= store.is_dirty();
    }
    println!(
        "[CORE] is_dirty() x200 (per call):    {:8.4} ms (acc={dirty_acc})",
        t0.elapsed().as_secs_f64() * 1000.0 / 200.0
    );

    let t0 = Instant::now();
    for i in 0..10 {
        store.rename_lesson(
            "section1",
            "section1-u1",
            "section1-u1-l1",
            format!("Edit {i}"),
        );
    }
    println!(
        "[CORE] rename_lesson + push_undo (ea):{:8.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0 / 10.0
    );

    let t0 = Instant::now();
    for _ in 0..10 {
        assert!(store.undo());
    }
    for _ in 0..10 {
        assert!(store.redo());
    }
    println!(
        "[CORE] undo+redo (per op):            {:8.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0 / 20.0
    );

    let validator = NativeCourseValidator;
    let t0 = Instant::now();
    let vres = validator.validate_bundle(&store.bundle);
    println!(
        "[CORE] validate_bundle ({} probs):    {:8.2} ms",
        vres.problems.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );

    let t0 = Instant::now();
    let lprobs = validator.lint_bundle_with_dir(&store.bundle, Some(course_dir));
    println!(
        "[CORE] lint_bundle_with_dir ({} p):   {:8.2} ms",
        lprobs.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );

    let t0 = Instant::now();
    let stats = OverviewStats::compute(&store.bundle, &vres.problems);
    println!(
        "[CORE] OverviewStats::compute ({}s):  {:8.2} ms",
        stats.section_count,
        t0.elapsed().as_secs_f64() * 1000.0
    );

    let t0 = Instant::now();
    let health = audit_course_summary(&store.bundle, 400, 30);
    println!(
        "[CORE] audit_course_summary ({} f):   {:8.2} ms",
        health.findings.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    validator
}

fn perf_bench_gui_frames(
    course_dir: std::path::PathBuf,
    data_root: std::path::PathBuf,
    samples: &mut PerfSamples,
) -> (TurnaEditorApp, Context) {
    // 2. Headless GUI frame-time benchmarks
    let t0 = Instant::now();
    let mut app =
        TurnaEditorApp::new_for_test(Some(course_dir.clone()), data_root, AppSettings::default());
    println!(
        "[GUI]  App open_course_dir_immediate: {:8.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );

    let ctx = make_headless_ctx();

    // Select a listening lesson (Blueprint) and an intro lesson (Form)
    app.selected = SelectedNode::Lesson {
        section_id: "section1".to_string(),
        unit_id: "section1-u1".to_string(),
        lesson_id: "section1-u1-l1".to_string(),
    };

    // Expand all sections & units in tree to stress large course flow editing
    app.workspace.apply_preset(WorkspacePreset::Authoring);
    app.tree_state.force_open = Some(true);
    let _ = measure_frames(&ctx, &mut app, 2, 1);

    app.editor_state.lesson_tab = LessonTab::Form;
    let ms_author_form = measure_frames(&ctx, &mut app, 2, 15);
    samples.ms_author_form = ms_author_form;
    println!(
        "[GUI]  Authoring (Tree+EditorForm+Teacher): {:7.3} ms/frame ({:.1} FPS)",
        ms_author_form,
        1000.0 / ms_author_form
    );

    // Switch to Blueprint tab on a listening lesson
    app.selected = SelectedNode::Lesson {
        section_id: "section1".to_string(),
        unit_id: "section1-u1".to_string(),
        lesson_id: "section1-u1-l3".to_string(),
    };
    app.editor_state.lesson_tab = LessonTab::Blueprint;
    let ms_blueprint = measure_frames(&ctx, &mut app, 2, 15);
    samples.ms_blueprint = ms_blueprint;
    println!(
        "[GUI]  Authoring (Tree+Blueprint+Teacher):  {:7.3} ms/frame ({:.1} FPS)",
        ms_blueprint,
        1000.0 / ms_blueprint
    );

    // Overview pane
    app.workspace.apply_preset(WorkspacePreset::QualityReview);
    app.workspace.focus_or_open(Pane::Overview);
    let ms_overview = measure_frames(&ctx, &mut app, 2, 10);
    samples.ms_overview = ms_overview;
    println!(
        "[GUI]  Overview + Tree + Validation:        {:7.3} ms/frame ({:.1} FPS)",
        ms_overview,
        1000.0 / ms_overview
    );

    // Resources Vocab table (1,500 rows)
    app.workspace.focus_or_open(Pane::Resources);
    app.resources_state.tab = ResourceTab::Vocab;
    let ms_res_vocab = measure_frames(&ctx, &mut app, 2, 10);
    samples.ms_res_vocab = ms_res_vocab;
    println!(
        "[GUI]  Resources (1500 Vocab rows):         {:7.3} ms/frame ({:.1} FPS)",
        ms_res_vocab,
        1000.0 / ms_res_vocab
    );

    // Teacher Inline Author
    app.workspace.focus_or_open(Pane::Teacher);
    app.teacher_state.sub_mode = TeacherSubMode::InlineAuthor;
    let ms_teacher_inline = measure_frames(&ctx, &mut app, 2, 10);
    samples.ms_teacher_inline = ms_teacher_inline;
    println!(
        "[GUI]  Teacher Inline Author:               {:7.3} ms/frame ({:.1} FPS)",
        ms_teacher_inline,
        1000.0 / ms_teacher_inline
    );

    // Teacher Vocab Table (1,500 rows)
    app.teacher_state.sub_mode = TeacherSubMode::VocabTable;
    let ms_teacher_vocab = measure_frames(&ctx, &mut app, 2, 10);
    samples.ms_teacher_vocab = ms_teacher_vocab;
    println!(
        "[GUI]  Teacher Vocab Table (1500 rows):     {:7.3} ms/frame ({:.1} FPS)",
        ms_teacher_vocab,
        1000.0 / ms_teacher_vocab
    );

    // Command Palette open
    app.dialogs.palette_state.trigger_open();
    app.dialogs.palette_state.query = "第1课".to_string();
    let ms_palette = measure_frames(&ctx, &mut app, 2, 15);
    samples.ms_palette = ms_palette;
    println!(
        "[GUI]  Command Palette (576 lessons):       {:7.3} ms/frame ({:.1} FPS)",
        ms_palette,
        1000.0 / ms_palette
    );
    app.dialogs.palette_state.open = false;

    // Copilot refresh
    let t0 = Instant::now();
    app.copilot_state.refresh(&app.store);
    println!(
        "[GUI]  CopilotState::refresh:               {:7.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );

    // Save pipeline
    app.store.rename_lesson(
        "section1",
        "section1-u1",
        "section1-u1-l1",
        "Saved Title".to_string(),
    );
    let t0 = Instant::now();
    let ok = app.do_save();
    println!(
        "[GUI]  app.do_save() (ok={ok}):             {:7.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    (app, ctx)
}

fn perf_bench_interactive_stress(
    tmp_path: &Path,
    app: &mut TurnaEditorApp,
    ctx: &Context,
    validator: &NativeCourseValidator,
    samples: &mut PerfSamples,
) {
    // 3. Interactive smoothness & stress scenarios
    println!("\n--- INTERACTIVE SMOOTHNESS & STRESS BENCHMARKS ---");

    // 3a. Interactive keystroke typing stress: Authoring preset + Overview BOTH visibly open
    app.workspace.apply_preset(WorkspacePreset::Authoring);
    app.workspace.open_floating(Pane::Overview);
    app.selected = SelectedNode::Lesson {
        section_id: "section1".to_string(),
        unit_id: "section1-u1".to_string(),
        lesson_id: "section1-u1-l1".to_string(),
    };
    app.editor_state.lesson_tab = LessonTab::Form;
    let _ = measure_frames(ctx, app, 2, 1);
    let typing_frames = 20usize;
    let typing_chars = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let t0 = Instant::now();
    for i in 0..typing_frames {
        app.store.mark_content_mutated();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(i as f64 / 60.0),
            events: vec![egui::Event::Text(
                typing_chars[i % typing_chars.len()].to_string(),
            )],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.render_frame(ui));
        out.textures_delta.clear();
    }
    let ms_typing = t0.elapsed().as_secs_f64() * 1000.0 / typing_frames as f64;
    samples.ms_typing = ms_typing;
    println!(
        "[GUI]  Keystroke Typing (Authoring+Overview): {:7.3} ms/frame ({:.1} FPS)",
        ms_typing,
        1000.0 / ms_typing
    );

    // 3b. Pointer-move 144Hz stress (30 frames each)
    app.workspace.apply_preset(WorkspacePreset::Authoring);
    app.editor_state.lesson_tab = LessonTab::Form;
    let ms_ptr_author = measure_frames_pointer_move(ctx, app, 2, 30);
    samples.ms_ptr_author = ms_ptr_author;
    println!(
        "[GUI]  PointerMove 144Hz (Authoring):         {:7.3} ms/frame ({:.1} FPS)",
        ms_ptr_author,
        1000.0 / ms_ptr_author
    );

    app.workspace.focus_or_open(Pane::Resources);
    app.resources_state.tab = ResourceTab::Vocab;
    let ms_ptr_res = measure_frames_pointer_move(ctx, app, 2, 30);
    samples.ms_ptr_res = ms_ptr_res;
    println!(
        "[GUI]  PointerMove 144Hz (Resources Vocab):   {:7.3} ms/frame ({:.1} FPS)",
        ms_ptr_res,
        1000.0 / ms_ptr_res
    );

    // 3c. Health View (400 findings inside Overview pane)
    app.workspace.apply_preset(WorkspacePreset::QualityReview);
    app.workspace.focus_or_open(Pane::Overview);
    app.overview_state.show_health = true;
    let t_href = Instant::now();
    app.overview_state.health.refresh(&app.store);
    let href_ms = t_href.elapsed().as_secs_f64() * 1000.0;
    let health_findings_cnt = app.overview_state.health.findings.len();
    let ms_health = measure_frames(ctx, app, 2, 10);
    samples.ms_health = ms_health;
    println!(
        "[GUI]  Health Panel ({health_findings_cnt} findings, refresh {href_ms:.1}ms): {:7.3} ms/frame ({:.1} FPS)",
        ms_health,
        1000.0 / ms_health
    );
    app.overview_state.show_health = false;

    // 3d. Manifest Audio dialog (1,500 rows)
    app.workspace.apply_preset(WorkspacePreset::Authoring);
    app.dialogs.manifest_dialog.audio_doc.assets = (0..1500)
        .map(|i| {
            let mut e = AudioManifestEntry::new(format!("media/audio/dlg_{i:04}.mp3"));
            e.lesson_id = Some(format!("section{}-u1-l1", (i % 12) + 1));
            e.speakers = vec!["Ayse".to_string(), "Ali".to_string()];
            e.text = format!("Merhaba, bugun kelime{i} hakkinda konusuyoruz.");
            e.review_status = if i % 3 == 0 {
                "approved".to_string()
            } else {
                "generated".to_string()
            };
            e
        })
        .collect();
    app.dialogs.manifest_dialog.tab = ManifestTab::Audio;
    app.dialogs.manifest_dialog.open = true;
    let ms_manifest_audio = measure_frames(ctx, app, 2, 15);
    samples.ms_manifest_audio = ms_manifest_audio;
    println!(
        "[GUI]  Manifest Audio Dialog (1500 rows):     {:7.3} ms/frame ({:.1} FPS)",
        ms_manifest_audio,
        1000.0 / ms_manifest_audio
    );
    app.dialogs.manifest_dialog.open = false;
    app.dialogs.manifest_dialog.audio_doc.assets.clear();

    // 3e. CoursePlan dialog (12 sections + 2,000 lexicon rows loaded; `tab` is private so Outline renders)
    app.dialogs.course_plan_state.current.sections = (0..12)
        .map(|i| PlannedSection {
            id: format!("section{}", i + 1),
            title: format!("第 {} 章规划", i + 1),
            level: "A1".to_string(),
            can_do: format!("掌握第 {} 章核心交际表达", i + 1),
            lesson_count: 12,
            new_word_ids: (0..40).map(|w| format!("pw_{:04}", i * 40 + w)).collect(),
            review_word_ids: Vec::new(),
            generated: i % 2 == 0,
            unit_count: 4,
            lessons_per_unit: 3,
            template_mix: vec!["intro".to_string(), "practice".to_string()],
            brief: String::new(),
            review_terms: Vec::new(),
        })
        .collect();
    app.dialogs.course_plan_state.current.global_vocab = (0..2000)
        .map(|i| PlannedWord {
            id: format!("pw_{i:04}"),
            term: format!("planword{i}"),
            translation: format!("规划词条释义 {i}"),
            pos: "noun".to_string(),
            introduced_in_section: format!("section{}", (i % 12) + 1),
        })
        .collect();
    app.dialogs.course_plan_state.open = true;
    let ms_course_plan = measure_frames(ctx, app, 2, 15);
    samples.ms_course_plan = ms_course_plan;
    println!(
        "[GUI]  CoursePlan Dialog (2000 vocab loaded): {:7.3} ms/frame ({:.1} FPS)",
        ms_course_plan,
        1000.0 / ms_course_plan
    );
    app.dialogs.course_plan_state.open = false;

    // 3f. Valid 12-section large course: validate_and_lint_bundle + incremental 1-lesson do_save()
    let valid_course_dir = tmp_path.join("valid-large-course");
    let valid_data_root = tmp_path.join("valid-appdata");
    let valid_bundle = build_valid_large_course_bundle();
    write_files_to_dir(&valid_bundle, &valid_course_dir).expect("write valid large course");

    let t0 = Instant::now();
    let v_and_l = validator.validate_and_lint_bundle(&valid_bundle, Some(&valid_course_dir));
    println!(
        "[CORE] validate_and_lint_bundle (valid, ok={}, {} probs): {:7.2} ms",
        v_and_l.ok,
        v_and_l.problems.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    assert!(
        v_and_l.ok,
        "valid benchmark bundle must have 0 validation errors, got {} errors (first: {:?})",
        v_and_l.error_count,
        v_and_l
            .problems
            .iter()
            .find(|p| p.level == turna_course_core::ProblemLevel::Error)
    );

    let mut valid_app = TurnaEditorApp::new_for_test(
        Some(valid_course_dir),
        valid_data_root,
        AppSettings::default(),
    );
    valid_app.store.rename_lesson(
        "section1",
        "section1-u1",
        "section1-u1-l1",
        "Incremental Saved Title".to_string(),
    );
    let t0 = Instant::now();
    let valid_save_ok = valid_app.do_save();
    println!(
        "[GUI]  Valid incremental 1-lesson do_save() (ok={valid_save_ok}): {:7.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    assert!(
        valid_save_ok,
        "valid large course incremental save must succeed"
    );
}

fn perf_gate_frame_budget(samples: &PerfSamples) {
    // Frame budget gate: release build headless CPU cost must stay far below 16.7 ms.
    let frame_budget_ms = 16.7_f64;
    let gate_samples = [
        ("Authoring Form", samples.ms_author_form),
        ("Authoring Blueprint", samples.ms_blueprint),
        ("Overview", samples.ms_overview),
        ("Resources Vocab 1500", samples.ms_res_vocab),
        ("Teacher Inline", samples.ms_teacher_inline),
        ("Teacher Vocab 1500", samples.ms_teacher_vocab),
        ("Command Palette", samples.ms_palette),
        ("Keystroke Typing", samples.ms_typing),
        ("PointerMove Authoring", samples.ms_ptr_author),
        ("PointerMove Resources", samples.ms_ptr_res),
        ("Health Panel", samples.ms_health),
        ("Manifest Audio 1500", samples.ms_manifest_audio),
        ("CoursePlan 2000", samples.ms_course_plan),
    ];
    for (label, ms) in gate_samples {
        assert!(
            ms.is_finite() && ms < frame_budget_ms,
            "perf gate exceeded: {label} = {ms:.3} ms/frame (budget {frame_budget_ms:.1} ms)"
        );
    }
    println!(
        "\n[GATE] All {} headless frame-budget samples < {:.1} ms/frame",
        gate_samples.len(),
        frame_budget_ms
    );
}

#[test]
#[ignore]
fn perf_bench_large_course_full_suite() {
    let mut suite = perf_setup_large_course();
    let validator = perf_bench_core_microbenchmarks(&suite.course_dir);
    let (mut app, ctx) = perf_bench_gui_frames(
        suite.course_dir.clone(),
        suite.data_root.clone(),
        &mut suite.samples,
    );
    perf_bench_interactive_stress(
        suite.tmp.path(),
        &mut app,
        &ctx,
        &validator,
        &mut suite.samples,
    );
    perf_gate_frame_budget(&suite.samples);
}

#[test]
#[ignore = "headless perf gate; run in CI or via `cargo test --release -p turna-gui perf_gate -- --ignored --nocapture`"]
fn perf_gate_headless_frame_budget() {
    perf_bench_large_course_full_suite();
}
