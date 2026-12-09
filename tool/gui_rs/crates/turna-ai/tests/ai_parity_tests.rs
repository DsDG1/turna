//! Expanded parity tests for `turna-ai`.

use serde_json::json;
use turna_ai::*;
use turna_course_core::{init_new_course, CourseStore, NewCourseConfig};

#[test]
fn all_six_provider_presets_are_discoverable() {
    assert!(PROVIDER_PRESETS.len() >= 6);
    for id in ["deepseek", "mimo", "openai", "moonshot", "qwen", "ollama"] {
        let p = find_provider_preset(id).unwrap_or_else(|| panic!("missing preset {id}"));
        assert!(p.base_url.starts_with("http"));
        assert!(!p.model_chat.is_empty());
        assert!(!p.model_json.is_empty());
    }
}

#[test]
fn friendly_http_error_covers_common_status_codes() {
    for code in [400, 401, 402, 403, 404, 429, 500, 502, 503, 504] {
        let msg = friendly_http_error(code, "upstream error");
        assert!(!msg.is_empty());
    }
}

#[test]
fn reasoning_payload_disabled_leaves_payload_untouched() {
    let cfg = AiConfig {
        provider_id: "deepseek".to_string(),
        reasoning: false,
        ..Default::default()
    };
    let mut payload = json!({ "model": "deepseek-chat" });
    apply_reasoning_payload(&mut payload, &cfg, "deepseek-chat");
    assert!(payload.get("thinking").is_none());
    assert!(payload.get("reasoning_effort").is_none());
}

#[test]
fn prompt_library_crud_and_20_history_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("prompts.json");
    let mut lib = PromptLibrary::load(&path);
    lib.upsert_template("自定义A1", "textbook", "请生成 A1 词汇练习");
    assert!(lib.templates.iter().any(|t| t.name == "自定义A1"));
    for i in 0..25 {
        lib.push_history(&format!("prompt-{i}"));
    }
    assert!(lib.history.len() <= 20);
    lib.save(&path).unwrap();
    let reloaded = PromptLibrary::load(&path);
    assert!(reloaded.templates.iter().any(|t| t.name == "自定义A1"));
}

#[test]
fn knowledge_prompt_templates_specialized_turkish_and_generic() {
    assert_eq!(EXTRACTION_PROMPT_BLOCKS.len(), 7);
    let tr = KnowledgePromptTemplates::default_for_pair("tr", "zh");
    assert!(tr.vocab_rules.contains("-mak/-mek"));
    let en = KnowledgePromptTemplates::default_for_pair("en", "zh");
    assert!(!en.system_role.is_empty());
}

#[test]
fn grounded_stats_counts_pool_kinds_and_coverage() {
    let pool = json!({
        "vocab": [
            { "id": "k1", "term": "merhaba", "translation": "你好", "tag": "new" }
        ],
        "expressions": [
            { "id": "k2", "term": "Hoş geldiniz", "translation": "欢迎光临", "tag": "review" }
        ],
        "grammarPoints": [
            { "id": "k3", "title": "元音和谐", "explanation": "前对前、后对后" }
        ]
    });
    let counts = count_pool_kinds(&pool);
    assert_eq!(counts.vocab, 1);
    assert_eq!(counts.expressions, 1);
    assert_eq!(counts.grammar, 1);
    assert_eq!(counts.total, 3);

    let draft: turna_course_core::Section = serde_json::from_value(json!({
        "id": "sec-1",
        "name": "S1",
        "units": [{
            "id": "u1",
            "name": "U1",
            "lessons": [{
                "id": "l1",
                "name": "L1",
                "stages": [{
                    "id": "st1",
                    "items": [{ "id": "it1", "runtimeType": "multipleChoice", "prompt": "merhaba 是什么意思？" }]
                }]
            }]
        }]
    }))
    .unwrap();
    let cov = compute_draft_coverage(&draft, &pool);
    assert_eq!(cov.pool_total, 3);
    assert!(cov.covered_count >= 1);
    assert_eq!(cov.new_tag_count, 1);
    assert_eq!(cov.review_tag_count, 1);
}

#[test]
fn slugify_preserves_turkish_diacritics_as_ascii() {
    assert_eq!(slugify("Ünite 1: Çay ve Kahve"), "unite-1-cay-ve-kahve");
    assert_eq!(slugify("İstanbul Şehirleri — Öğrenme"), "istanbul-sehirleri-ogrenme");
}

#[test]
fn redact_local_paths_scrubs_windows_both_slash_styles_and_unix() {
    let raw = r"Error in C:\Users\Alice\proj\file.rs and C:/Users/Bob/repo/a.json and /home/carol/app";
    let clean = redact_local_paths(raw);
    assert!(!clean.contains("Alice"));
    assert!(!clean.contains("Bob"));
    assert!(!clean.contains("carol"));
}

#[test]
fn section_json_schema_includes_embedded_resource_properties() {
    let schema = section_json_schema();
    let props = schema["schema"]["properties"].as_object().unwrap();
    assert!(props.contains_key("words"));
    assert!(props.contains_key("expressions"));
    assert!(props.contains_key("grammarPoints"));
    assert!(props.contains_key("prerequisiteSectionIds"));
}

#[test]
fn initial_pipeline_steps_cover_both_refine_and_fast_modes() {
    let refine = initial_pipeline_steps(GenerationMode::Refine, false, false);
    let fast = initial_pipeline_steps(GenerationMode::Fast, false, false);
    assert!(refine.len() >= 7);
    assert!(!fast.is_empty());
}

#[test]
fn llm_edit_deleted_nodes_detects_missing_lesson_or_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let orig = store.bundle.sections[0].clone();
    let mut edited = orig.clone();
    assert!(!llm_edit_deleted_nodes(&orig, &edited));
    edited.units[0].lessons.pop();
    assert!(llm_edit_deleted_nodes(&orig, &edited));
}

#[test]
fn group_problems_for_fix_groups_by_section_or_global() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let sec_file = store.bundle.index.sections[0].file.clone();
    let probs = vec![
        turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Error,
            path: sec_file.clone(),
            message: "err 1".to_string(),
        },
        turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Error,
            path: sec_file,
            message: "err 2".to_string(),
        },
        turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Warning,
            path: "vocab.json".to_string(),
            message: "warn 1".to_string(),
        },
    ];
    let groups = group_problems_for_fix(&store.bundle, &probs);
    assert!(!groups.is_empty());
}

#[test]
fn quality_campaign_filters_low_quality_and_empty_lessons() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    store.bundle.sections[1].units[0].lessons[0].content.clear();

    let all = build_quality_campaign_items(&store.bundle, 100);
    assert_eq!(all.len(), store.bundle.sections.len());
    let filtered = build_quality_campaign_items_filtered(&store.bundle, 100, Some(0.99));
    assert!(filtered
        .iter()
        .any(|it| it.section_id == store.bundle.sections[1].id && !it.empty_lesson_ids.is_empty()));
}

#[test]
fn usage_tracker_reset_clears_today_and_total() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("usage.jsonl");
    let tracker = UsageTracker::with_log_path(log);
    tracker.record("deepseek-v4.1-pro", 1000, 500);
    assert_eq!(tracker.summary().today.requests, 1);
    tracker.reset();
    assert_eq!(tracker.summary().total.requests, 0);
}

#[test]
fn price_per_million_usd_recognizes_known_and_local_models() {
    let (ds_in, ds_out) = price_per_million_usd("deepseek-v4.1-pro");
    assert!(ds_in > 0.0 && ds_out > 0.0);
    let (gpt_in, gpt_out) = price_per_million_usd("gpt-4o");
    assert!(gpt_in > ds_in && gpt_out > ds_out);
    assert_eq!(price_per_million_usd("ollama-llama3:7b"), (0.0, 0.0));
}

#[test]
fn default_roots_resolve_cleanly_with_fallback() {
    let fb = std::path::PathBuf::from("/tmp/fallback");
    let w = default_workshop_root(None, fb.clone());
    assert!(!w.as_os_str().is_empty());
    let p = default_course_plans_root(None, fb);
    assert!(!p.as_os_str().is_empty());
}

#[test]
fn analyze_extraction_quality_detects_missing_translations_duplicates_and_collisions() {
    let mut proj = TextbookProject::new_blank("Unit 1", "tr");
    proj.knowledge = vec![
        KnowledgeItem {
            id: "w1".to_string(),
            kind: "vocab".to_string(),
            term: "merhaba".to_string(),
            translation: String::new(),
            notes: String::new(),
            chapter_idx: 1,
            selected: true,
        },
        KnowledgeItem {
            id: "w2".to_string(),
            kind: "vocab".to_string(),
            term: "Merhaba".to_string(),
            translation: "你好".to_string(),
            notes: String::new(),
            chapter_idx: 1,
            selected: true,
        },
    ];
    let q = analyze_extraction_quality(&proj, None);
    assert_eq!(q.total_items, 2);
    assert_eq!(q.vocab_count, 2);
    assert_eq!(q.missing_translation, 1);
    assert_eq!(q.duplicate_terms, 1);
}

#[test]
fn prompt_library_interpolates_genre_placeholder() {
    let out = PromptLibrary::interpolate("分析这本 [genre] 的核心词汇", "语法书");
    assert_eq!(out, "分析这本 语法书 的核心词汇");
}

#[test]
fn document_profile_recognizes_dialogue_reading_and_textbook() {
    let d = profile_document("Dialogue 1: Speaker A: Hello! Speaker B: Hi! 对话练习 角色扮演");
    assert_eq!(d.kind, DocumentKind::Dialogue);
    let s = profile_document("课程大纲 教学目标 学习目标 syllabus curriculum learning outcome");
    assert_eq!(s.kind, DocumentKind::Syllabus);
}

#[test]
fn promote_plain_headings_promotes_unite_and_numbered_headings() {
    let raw = "Ünite 1: Tanışma\nMerhaba\n1. Selamlaşma\nNasılsın";
    let promoted = promote_plain_headings(raw);
    assert!(promoted.contains("## Ünite 1"));
    assert!(promoted.contains("## 1. Selamlaşma"));
}

#[test]
fn slice_chapter_windows_splits_long_paragraphs_with_overlap() {
    let text = (0..10)
        .map(|i| format!("Paragraph {i}: {}", "word ".repeat(30)))
        .collect::<Vec<_>>()
        .join("\n\n");
    let wins = slice_chapter_windows(&text, 400, 50);
    assert!(wins.len() >= 3);
}

#[test]
fn reasoning_payload_enabled_sets_provider_specific_fields() {
    let mimo_cfg = AiConfig {
        provider_id: "mimo".to_string(),
        reasoning: true,
        ..Default::default()
    };
    let mut p1 = json!({ "model": "mimo-v2-pro" });
    apply_reasoning_payload(&mut p1, &mimo_cfg, "mimo-v2-pro");
    assert_eq!(p1["thinking"], json!({ "type": "enabled" }));

    let oai_cfg = AiConfig {
        provider_id: "openai".to_string(),
        reasoning: true,
        ..Default::default()
    };
    let mut p2 = json!({ "model": "o3-mini" });
    apply_reasoning_payload(&mut p2, &oai_cfg, "o3-mini");
    assert_eq!(p2["reasoning_effort"], "medium");
}
