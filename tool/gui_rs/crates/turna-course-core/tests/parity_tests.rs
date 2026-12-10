//! Expanded parity integration tests for `turna-course-core`.

use serde_json::json;
use turna_course_core::*;

#[test]
fn all_17_interaction_types_roundtrip_and_switch() {
    for &src in InteractionType::ALL {
        let item = src.default_item_json();
        assert_eq!(item["runtimeType"], src.as_str());
        assert!(!src.label().is_empty());
        assert!(!src.field_specs().is_empty());
        let switched = switch_runtime_type(&item, InteractionType::MultipleChoice);
        assert_eq!(switched["runtimeType"], "multipleChoice");
    }
}

#[test]
fn all_templates_default_content_and_switch_preserves_linked_grammar() {
    for &tpl in TemplateType::ALL {
        let mut lesson = Lesson {
            id: "l-sw-1".to_string(),
            name: "Test".to_string(),
            template: Some(tpl.as_str().to_string()),
            content: tpl.default_content(),
            ..Lesson::default()
        };
        lesson.content.insert(
            "linkedGrammarPointIds".to_string(),
            json!(["gp-1"]),
        );
        switch_template(&mut lesson, TemplateType::Practice);
        assert_eq!(lesson.template.as_deref(), Some("practice"));
        assert_eq!(
            lesson.content.get("linkedGrammarPointIds"),
            Some(&json!(["gp-1"]))
        );
    }
}

#[test]
fn all_5_canonical_guide_blocks_have_runtime_type_and_id() {
    for kind in GUIDE_BLOCK_TYPES {
        let blk = default_guide_block(kind);
        assert_eq!(blk["runtimeType"].as_str(), Some(*kind));
        assert!(!blk["id"].as_str().unwrap_or("").is_empty());
    }
    let page = default_guide_page("导览首页");
    assert_eq!(page["title"], "导览首页");
    assert!(page["blocks"].as_array().is_some_and(|a| !a.is_empty()));
}

#[test]
fn pedagogy_cefr_levels_and_arrange_choice() {
    for lvl in ["A1", "A2", "B1", "B2", "C1", "C2"] {
        assert!(is_valid_cefr_level(lvl));
        let rule = level_rule(lvl);
        assert!(rule.sentence_words >= 4);
    }
    assert!(!is_valid_cefr_level("Z9"));
    assert!(phase_two_prompt_block().contains("Phase Two"));

    let raw_opts: Vec<String> = ["Merhaba", "Evet", "Hayır", "Su"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let (opts, idx) = arrange_choice(&raw_opts, 0, "seed-1", 2).unwrap();
    assert_eq!(opts.len(), 4);
    assert_eq!(idx, 2);
    assert_eq!(opts[idx], "Merhaba");
}

#[test]
fn pedagogy_evaluates_lesson_difficulty_and_option_balance() {
    let mut lesson = Lesson {
        id: "l-ped".to_string(),
        name: "Pedagogy".to_string(),
        template: Some("practice".to_string()),
        ..Lesson::default()
    };
    lesson.content.insert(
        "subLessons".to_string(),
        json!([{
            "id": "sub-1",
            "title": "Sub 1",
            "stages": [{
                "id": "st-1",
                "name": "s1",
                "items": [{
                    "id": "mc-1",
                    "runtimeType": "multipleChoice",
                    "prompt": "Pick one",
                    "options": ["a", "very very very very long distractor option text"],
                    "correctIndex": 0
                }]
            }]
        }]),
    );
    let findings = evaluate_lesson_pedagogy(&lesson, "A1", &[]);
    assert!(findings.iter().any(|f| !f.message.is_empty()));
}

#[test]
fn turkish_folding_and_answer_matching_handle_dotted_and_dotless_i() {
    assert_eq!(fold_turkish("İSTANBUL"), "istanbul");
    assert_eq!(fold_turkish("IĞDIR"), fold_turkish("ığdır"));
    assert_eq!(fold_turkish("IĞDIR"), "iğdir");
    assert!(matches_course_answer("İstanbul!", "istanbul", &[] as &[&str]));
    assert!(matches_course_answer("selam", "merhaba", &["Selam!"]));
    assert!(!matches_course_answer("", "merhaba", &[] as &[&str]));
}

#[test]
fn read_aloud_lcs_exact_partial_and_fail() {
    let exact = score_read_aloud("Merhaba dünya nasılsın", "merhaba dunya nasilsin");
    assert!(exact.passed);
    assert!((exact.ratio - 1.0).abs() < 1e-6);

    let fail = score_read_aloud("Merhaba dünya nasılsın bugün", "elma");
    assert!(!fail.passed);
    assert!(fail.ratio < K_READ_ALOUD_PASS_RATIO);
}

#[test]
fn review_pool_sampling_respects_count_and_is_deterministic_with_seed() {
    let pool: Vec<_> = (0..12)
        .map(|i| {
            json!({
                "id": format!("it-{i}"),
                "runtimeType": if i % 2 == 0 { "multipleChoice" } else { "fillBlank" }
            })
        })
        .collect();
    let policy = json!({
        "minItems": 5,
        "maxItems": 5,
        "typeWeights": { "multipleChoice": 3.0, "fillBlank": 1.0 }
    });
    let a = sample_review_pool(&pool, Some(&policy), Some(42));
    let b = sample_review_pool(&pool, Some(&policy), Some(42));
    assert_eq!(a, b);
    assert_eq!(a.len(), 5);
}

#[test]
fn media_service_rejects_all_unsafe_schemes_and_traversal() {
    for bad in [
        "../secret.mp3",
        "media/../../etc/passwd",
        "http://evil.example/a.mp3",
        "https://evil.example/a.png",
        "javascript:alert(1)",
        "C:\\Windows\\win.ini",
    ] {
        assert!(reject_unsafe_media_value(bad).is_err(), "should reject {bad}");
    }
    assert!(is_internal_media_uri("anki://note/1"));
    assert!(is_internal_media_uri("turnapack://media/a.mp3"));
    assert!(!is_internal_media_uri("media/audio/a.mp3"));
    assert_eq!(safe_filename("hello world:2026.MP3"), "hello_world2026.mp3");
    assert_eq!(safe_filename("a/b:c*d?e.mp3"), "bcde.mp3");
}

#[test]
fn delete_section_checked_blocks_when_referenced_as_prereq() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let s0 = store.bundle.sections[0].id.clone();
    store.bundle.sections[1].prerequisite_section_ids = Some(vec![s0.clone()]);
    let err = store.delete_section_checked(&s0).unwrap_err();
    assert!(!err.is_empty());

    store.bundle.sections[1].prerequisite_section_ids = Some(Vec::new());
    assert!(store.delete_section_checked(&s0).unwrap());
}

#[test]
fn apply_lessons_into_unit_supports_skip_and_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let sid = store.bundle.sections[0].id.clone();
    let uid = store.bundle.sections[0].units[0].id.clone();
    let existing_lid = store.bundle.sections[0].units[0].lessons[0].id.clone();

    let draft_sec = Section {
        id: "draft-s".to_string(),
        name: "Draft".to_string(),
        units: vec![Unit {
            id: "draft-u".to_string(),
            name: "DU".to_string(),
            lessons: vec![
                Lesson {
                    id: existing_lid.clone(),
                    name: "Overwritten Name".to_string(),
                    ..Lesson::default()
                },
                Lesson {
                    id: "l-brand-new".to_string(),
                    name: "Brand New".to_string(),
                    ..Lesson::default()
                },
            ],
            ..Unit::default()
        }],
        ..Section::default()
    };

    let (added, overwritten) = apply_lessons_into_unit(&mut store, &sid, &uid, draft_sec.clone(), false);
    assert_eq!((added, overwritten), (1, 0));

    let (added2, overwritten2) = apply_lessons_into_unit(&mut store, &sid, &uid, draft_sec, true);
    assert_eq!((added2, overwritten2), (0, 2));
    assert_eq!(
        store.bundle.sections[0].units[0].lessons[0].name,
        "Overwritten Name"
    );
}

#[test]
fn merge_section_resources_extracts_and_deduplicates_embedded_resources() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let mut sec = Section {
        id: "s-emb".to_string(),
        name: "Embedded".to_string(),
        ..Section::default()
    };
    sec.extra.insert(
        "words".to_string(),
        json!([{ "id": "w-new-emb", "term": "kitap", "translation": "书" }]),
    );
    sec.extra.insert(
        "expressions".to_string(),
        json!([{ "id": "exp-new-emb", "term": "İyi günler", "translation": "祝您愉快" }]),
    );
    sec.extra.insert(
        "grammarPoints".to_string(),
        json!([{ "id": "gp-new-emb", "title": "元音和谐", "explanation": "前对前、后对后" }]),
    );

    let (v, e, g) = merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
    assert_eq!((v, e, g), (1, 1, 1));
    assert!(!sec.extra.contains_key("words"));
    assert!(store.bundle.vocab.iter().any(|x| x.id == "w-new-emb"));
    assert!(store.bundle.expressions.iter().any(|x| x.id == "exp-new-emb"));
    assert!(store
        .bundle
        .grammar_points
        .iter()
        .any(|x| x.id == "gp-new-emb"));
}

#[test]
fn humanize_problem_translates_common_errors() {
    let p = Problem {
        level: ProblemLevel::Error,
        path: "sections/s1.json".to_string(),
        message: "missing required field: wordId".to_string(),
    };
    let h = humanize_problem(&p);
    assert!(!h.is_empty());
}

#[test]
fn strip_html_decodes_entities_and_tags() {
    assert_eq!(
        strip_html("<b>Merhaba</b> &amp; <i>Dünya</i><br>OK"),
        "Merhaba & Dünya\nOK"
    );
}

#[test]
fn parse_csv_tags_handles_commas_and_pipes() {
    assert_eq!(parse_csv_tags("A1, greeting,  core "), vec!["A1", "greeting", "core"]);
    assert_eq!(parse_csv_tags("A1 | greeting | core"), vec!["A1", "greeting", "core"]);
}

#[test]
fn language_sound_dir_uses_language_code() {
    let dir = language_sound_dir("tr");
    assert_eq!(dir, "turkish");
    // Mirrors `tool/course_cli.py:sound_directory_for_language` (only `tr` maps to `turkish`).
    assert_eq!(language_sound_dir("fr"), "fr");
}

#[test]
fn empty_dialogue_and_reading_helpers_are_valid_objects() {
    let d = empty_dialogue_scene();
    assert!(d["characters"].is_array());
    assert!(d["turns"].is_array());

    let r = empty_reading_passage();
    assert!(r["paragraphs"].is_array());
}

#[test]
fn overview_stats_markdown_contains_language_and_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let stats = OverviewStats::compute(&store.bundle, &store.last_problems);
    let md = stats.to_markdown(&store.bundle.index.language);
    assert!(md.contains("tr"));
    assert!(stats.section_count >= 2);
}

#[test]
fn duplicate_and_term_conflict_detection() {
    let mut b = CourseBundle::default();
    b.vocab.push(VocabEntry {
        id: "w1".to_string(),
        term: "çay".to_string(),
        translation: "茶".to_string(),
        ..Default::default()
    });
    b.vocab.push(VocabEntry {
        id: "w2".to_string(),
        term: "ÇAY".to_string(),
        translation: "茶".to_string(),
        ..Default::default()
    });
    b.expressions.push(ExpressionEntry {
        id: "e1".to_string(),
        term: "çay".to_string(),
        translation: "红茶".to_string(),
        ..Default::default()
    });
    assert!(!detect_duplicates(&b).is_empty());
    assert_eq!(detect_term_conflicts(&b).len(), 1);
}

#[test]
fn unique_suffixed_id_avoids_collisions() {
    let existing: std::collections::HashSet<String> =
        ["sec-1".to_string(), "sec-1-2".to_string()].into_iter().collect();
    let next = unique_suffixed_id("sec-1", &existing, "sec");
    assert_eq!(next, "sec-1-3");
}

#[test]
fn resource_pack_export_and_import_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let pack_path = tmp.path().join("pack.json");
    export_resource_pack(&store.bundle, &pack_path).unwrap();

    let mut empty = CourseBundle::default();
    let counts = import_resource_pack(&mut empty, &pack_path, false).unwrap();
    assert_eq!(counts.vocab, store.bundle.vocab.len());
}

#[test]
fn pos_tags_and_lesson_types_include_canonical_values() {
    assert_eq!(POS_TAGS.len(), 10);
    for pos in [
        "noun",
        "verb",
        "adjective",
        "adverb",
        "pronoun",
        "preposition",
        "conjunction",
        "interjection",
        "numeral",
        "determiner",
    ] {
        assert!(POS_TAGS.contains(&pos), "missing POS tag {pos}");
    }
    assert_eq!(LESSON_TYPES.len(), 6);
    assert_eq!(ALLOWED_TAGS.len(), 16);
}

#[test]
fn media_service_rejects_data_uri_and_vbscript() {
    assert!(reject_unsafe_media_value("data:image/svg+xml,<svg/>").is_err());
    assert!(reject_unsafe_media_value("vbscript:msgbox(1)").is_err());
    assert!(reject_unsafe_media_value("media/images/tea.png").is_ok());
}

#[test]
fn normalize_course_answer_ignores_punctuation_and_extra_spaces() {
    assert_eq!(normalize_course_answer("  Merhaba,   dünya!  "), "merhaba dünya");
    assert_eq!(normalize_course_answer("Nasılsın?"), "nasilsin");
}

#[test]
fn read_aloud_fuzzy_matches_numbers_and_single_edit() {
    assert!(matches_read_aloud_word("5", "beş"));
    assert!(matches_read_aloud_word("merhaba", "merhab"));
    assert!(!matches_read_aloud_word("ev", "su"));
}

#[test]
fn guide_block_defaults_preserve_flutter_canonical_keys() {
    let cls = default_guide_block("classification");
    assert!(cls["categories"].is_array());
    assert!(cls["cards"].is_array());
    let sb = default_guide_block("suffixBuilder");
    assert!(sb["examples"].is_array());
    let wo = default_guide_block("wordOrder");
    assert!(wo["tokens"].is_array());
}

#[test]
fn health_audit_on_fresh_scaffold_produces_findings_and_repair_plan() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let findings = audit_course(&store.bundle, 100);
    let _plan = build_repair_plan(&findings, 20);
    assert!(compute_section_quality_mean(&store.bundle.sections[0], &store.bundle.vocab) >= 0.0);
}

#[test]
fn vocab_csv_export_and_import_roundtrip_preserves_extra() {
    let tmp = tempfile::tempdir().unwrap();
    let csv_path = tmp.path().join("vocab.csv");
    let mut v = VocabEntry {
        id: "w-csv-1".to_string(),
        term: "kahve".to_string(),
        translation: "咖啡".to_string(),
        pronunciation: Some("kah-ve".to_string()),
        tags: vec!["food".to_string(), "A1".to_string()],
        ..Default::default()
    };
    v.extra.insert("pos".to_string(), json!("noun"));
    export_vocab_csv(&[v], &csv_path).unwrap();
    let imported = import_vocab_csv(&csv_path).unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].id, "w-csv-1");
    assert_eq!(imported[0].term, "kahve");
    assert_eq!(imported[0].extra.get("pos"), Some(&json!("noun")));
}

#[test]
fn expression_and_grammar_csv_export_import_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let ep = tmp.path().join("expr.csv");
    let gp = tmp.path().join("grammar.csv");
    let exprs = vec![ExpressionEntry {
        id: "exp-1".to_string(),
        term: "Teşekkür ederim".to_string(),
        translation: "谢谢".to_string(),
        tags: vec!["polite".to_string()],
        ..Default::default()
    }];
    export_expressions_csv(&exprs, &ep).unwrap();
    let (exp_in, added_e) = import_expressions_csv(&[], &ep).unwrap();
    assert_eq!(added_e, 1);
    assert_eq!(exp_in.len(), 1);
    assert_eq!(exp_in[0].term, "Teşekkür ederim");

    let gpts = vec![GrammarPoint {
        id: "gp-1".to_string(),
        title: "复数后缀 -ler/-lar".to_string(),
        explanation: "根据前/后元音选择".to_string(),
        ..Default::default()
    }];
    export_grammar_csv(&gpts, &gp).unwrap();
    let (gp_in, added_g) = import_grammar_csv(&[], &gp).unwrap();
    assert_eq!(added_g, 1);
    assert_eq!(gp_in.len(), 1);
    assert_eq!(gp_in[0].id, "gp-1");
}

#[test]
fn scaffold_index_has_valid_manifest_version_and_sections() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = NewCourseConfig {
        language: "de".to_string(),
        display_name: "Deutsch A1".to_string(),
        section_count: 3,
        ..Default::default()
    };
    let bundle = init_new_course(tmp.path(), &cfg).unwrap();
    assert_eq!(bundle.index.language, "de");
    assert_eq!(bundle.sections.len(), 3);
    assert!(tmp.path().join("index.json").is_file());
    assert!(tmp.path().join("vocab.json").is_file());
}

#[test]
fn validator_catches_dangling_dialogue_interaction_id() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let lesson = &mut store.bundle.sections[0].units[0].lessons[0];
    lesson.template = Some("dialogue".to_string());
    lesson.content.clear();
    lesson.content.insert(
        "dialogueScene".to_string(),
        json!({
            "title": "Cafe",
            "characters": [{"id": "c1", "name": "Ali"}],
            "turns": [{"characterId": "c1", "text": "Merhaba", "interactionId": "missing-item-id"}]
        }),
    );
    lesson.content.insert(
        "stages".to_string(),
        json!([{"id": "st1", "name": "S1", "items": []}]),
    );
    let res = NativeCourseValidator.validate_bundle(&store.bundle);
    assert!(res
        .problems
        .iter()
        .any(|p| p.message.contains("missing-item-id") || p.message.contains("interactionId")));
}

#[test]
fn wave_b1_validator_rejects_external_audio_url_empty_intro_and_null_goal() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    // 1. Empty introducedInLessonId & explicit null learningGoal & padded CEFR level must fail validate
    if let Some(v) = store.bundle.vocab.first_mut() {
        v.level = Some(" A1 ".to_string());
        v.extra.insert("learningGoal".to_string(), serde_json::Value::Null);
        v.extra.insert("introducedInLessonId".to_string(), json!(""));
    }
    let val = NativeCourseValidator.validate_bundle(&store.bundle);
    assert!(!val.ok);
    assert!(val.problems.iter().any(|p| p.message.contains("unknown level")));
    assert!(val.problems.iter().any(|p| p.message.contains("learningGoal")));
    assert!(val
        .problems
        .iter()
        .any(|p| p.message.contains("introducedInLessonId")));

    // 2. External https:// audioAsset must be flagged as an error by lint (anki:// stays allowed)
    let tmp2 = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp2.path(), &NewCourseConfig::default()).unwrap();
    let mut store2 = CourseStore::new();
    store2.load(tmp2.path()).unwrap();
    store2.bundle.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": "lo-ext",
            "runtimeType": "listenOnly",
            "audioAsset": "https://evil.example/a.mp3",
            "transcript": "Merhaba"
        }));
    let lint = NativeCourseValidator.lint_bundle(&store2.bundle);
    assert!(
        lint.iter()
            .any(|p| p.level == ProblemLevel::Error && p.message.contains("https://evil.example/a.mp3")),
        "expected external URL audio error, got: {:?}",
        lint
    );

    // 3. language_sound_dir & resolve_course_asset_path traversal guard
    assert_eq!(language_sound_dir("tr"), "turkish");
    assert_eq!(language_sound_dir("fr"), "fr");
    assert_eq!(language_sound_dir("de-DE"), "de");
    assert!(resolve_course_asset_path(tmp2.path(), "tr", "../index.json").is_none());
    assert!(resolve_course_asset_path(tmp2.path(), "tr", "media/media/x.png").is_none());
}

#[test]
fn wave_b1_presets_pass_pedagogy_and_schema_helpers_work() {
    for pid in ["intro-3step", "practice-mix"] {
        let lesson = build_preset_lesson_with_vocab(pid, None, Some(("w-1", "Merhaba", "你好"))).unwrap();
        let findings = evaluate_lesson_pedagogy(&lesson, "A1", &[]);
        assert!(
            !findings.iter().any(|f| f.code == "sublesson_length" || f.code == "same_answer_index"),
            "preset {pid} failed pedagogy: {:?}",
            findings
        );
    }

    // switch_template preserves reviewPolicy and unknown keys
    let mut rev = build_preset_lesson("mastery-mix", None).unwrap();
    rev.template = Some("review".to_string());
    rev.content.insert("reviewPolicy".to_string(), json!({"minItems": 2, "maxItems": 4}));
    rev.content.insert("customNote".to_string(), json!("keep-me"));
    switch_template(&mut rev, TemplateType::Mastery);
    assert!(rev.content.get("reviewPolicy").is_some());
    assert_eq!(rev.content.get("customNote"), Some(&json!("keep-me")));

    // normalize_item migrates legacy correctAnswer and clamps multiSelect
    let mut legacy = json!({
        "runtimeType": "fillBlank",
        "sentence": "Merhaba ___",
        "correctAnswer": "dunya"
    });
    normalize_item(&mut legacy);
    assert_eq!(legacy["answer"], "dunya");
    assert!(legacy.get("correctAnswer").is_none());
    assert!(!legacy["id"].as_str().unwrap_or("").is_empty());

    // pedagogy_prompt_block includes CEFR, language pack, distractor rules, and Phase Two
    let pb = pedagogy_prompt_block("A2", "tr", "practice");
    assert!(pb.contains("CEFR A2"));
    assert!(pb.contains("元音和谐"));
    assert!(pb.contains("Phase Two"));

    // apply_units_into_section & bulk import single undo
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let sec_id = store.bundle.sections[0].id.clone();
    let mut inc = store.bundle.sections[0].clone();
    inc.id = "sec-inc".to_string();
    inc.units = vec![store.bundle.sections[0].units[0].clone_with_fresh_ids(Some("导入单元".to_string()))];
    let (added_u, _) = apply_units_into_section(&mut store, &sec_id, inc, false);
    assert_eq!(added_u, 1);
    assert!(store.bundle.sections[0].units.len() >= 2);
    assert!(store.undo());

    let summary = audit_course_summary(&store.bundle, 100, 20);
    assert!(!summary.scanned_at.is_empty());
    assert_eq!(summary.total_sections, store.bundle.sections.len());
}
