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
        lesson
            .content
            .insert("linkedGrammarPointIds".to_string(), json!(["gp-1"]));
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
    assert!(matches_course_answer(
        "İstanbul!",
        "istanbul",
        &[] as &[&str]
    ));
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
        assert!(
            reject_unsafe_media_value(bad).is_err(),
            "should reject {bad}"
        );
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

    let (added, overwritten) =
        apply_lessons_into_unit(&mut store, &sid, &uid, draft_sec.clone(), false);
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
    assert!(store
        .bundle
        .expressions
        .iter()
        .any(|x| x.id == "exp-new-emb"));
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
    assert_eq!(
        parse_csv_tags("A1, greeting,  core "),
        vec!["A1", "greeting", "core"]
    );
    assert_eq!(
        parse_csv_tags("A1 | greeting | core"),
        vec!["A1", "greeting", "core"]
    );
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
    let existing: std::collections::HashSet<String> = ["sec-1".to_string(), "sec-1-2".to_string()]
        .into_iter()
        .collect();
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
    assert_eq!(
        normalize_course_answer("  Merhaba,   dünya!  "),
        "merhaba dünya"
    );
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
        v.extra
            .insert("learningGoal".to_string(), serde_json::Value::Null);
        v.extra
            .insert("introducedInLessonId".to_string(), json!(""));
    }
    let val = NativeCourseValidator.validate_bundle(&store.bundle);
    assert!(!val.ok);
    assert!(val
        .problems
        .iter()
        .any(|p| p.message.contains("unknown level")));
    assert!(val
        .problems
        .iter()
        .any(|p| p.message.contains("learningGoal")));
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
            .any(|p| p.level == ProblemLevel::Error
                && p.message.contains("https://evil.example/a.mp3")),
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
        let lesson =
            build_preset_lesson_with_vocab(pid, None, Some(("w-1", "Merhaba", "你好"))).unwrap();
        let findings = evaluate_lesson_pedagogy(&lesson, "A1", &[]);
        assert!(
            !findings
                .iter()
                .any(|f| f.code == "sublesson_length" || f.code == "same_answer_index"),
            "preset {pid} failed pedagogy: {:?}",
            findings
        );
    }

    // switch_template strips reviewPolicy when switching away from review, while keeping unknown keys
    let mut rev = build_preset_lesson("mastery-mix", None).unwrap();
    rev.template = Some("review".to_string());
    rev.content.insert(
        "reviewPolicy".to_string(),
        json!({"minItems": 2, "maxItems": 4}),
    );
    rev.content
        .insert("customNote".to_string(), json!("keep-me"));
    switch_template(&mut rev, TemplateType::Mastery);
    assert!(rev.content.get("reviewPolicy").is_none());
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
    inc.units =
        vec![store.bundle.sections[0].units[0].clone_with_fresh_ids(Some("导入单元".to_string()))];
    let (added_u, _) = apply_units_into_section(&mut store, &sec_id, inc, false);
    assert_eq!(added_u, 1);
    assert!(store.bundle.sections[0].units.len() >= 2);
    assert!(store.undo());

    let summary = audit_course_summary(&store.bundle, 100, 20);
    assert!(!summary.scanned_at.is_empty());
    assert_eq!(summary.total_sections, store.bundle.sections.len());
}

#[test]
fn roundtrip_preserves_shell_metadata_and_in_memory_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let s0 = store.bundle.sections[0].id.clone();
    let s1 = store.add_section("Second Section", Some("A2".to_string()));
    let s1_idx = store
        .bundle
        .sections
        .iter()
        .position(|s| s.id == s1)
        .unwrap();
    store.bundle.sections[s1_idx].prerequisite_section_ids = Some(vec![s0.clone()]);
    assert!(store.save_with_validator(&NativeCourseValidator).ok);

    // Strip optional fields from section JSON body while keeping them on index shell.
    let sec_file = tmp.path().join(format!("sections/{s1}.json"));
    let mut raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&sec_file).unwrap()).unwrap();
    raw.as_object_mut().unwrap().remove("level");
    raw.as_object_mut()
        .unwrap()
        .remove("prerequisiteSectionIds");
    std::fs::write(&sec_file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

    let mut reloaded = CourseStore::new();
    reloaded.load(tmp.path()).unwrap();
    let r_idx = reloaded
        .bundle
        .sections
        .iter()
        .position(|s| s.id == s1)
        .unwrap();
    assert_eq!(reloaded.bundle.sections[r_idx].level.as_deref(), Some("A2"));
    assert_eq!(
        reloaded.bundle.sections[r_idx].prerequisite_section_ids,
        Some(vec![s0.clone()])
    );
    assert!(reloaded.save_with_validator(&NativeCourseValidator).ok);

    let disk_idx: CourseIndex =
        serde_json::from_str(&std::fs::read_to_string(tmp.path().join("index.json")).unwrap())
            .unwrap();
    let d_shell = disk_idx.sections.iter().find(|s| s.id == s1).unwrap();
    assert_eq!(d_shell.level.as_deref(), Some("A2"));
    assert_eq!(d_shell.prerequisite_section_ids, Some(vec![s0]));

    // Verify in-memory validation catches unsaved in-memory error without reading disk.
    let orig_sid = reloaded.bundle.sections[0].id.clone();
    reloaded.bundle.sections[0].id.clear();
    let (errs, _) = reloaded.run_validation(&NativeCourseValidator);
    assert!(!errs.is_empty());

    // Also test cloning section & unit + Unit::clone_with_fresh_ids clearing prereqs.
    reloaded.bundle.sections[0].id = orig_sid;
    reloaded.bundle.sections[0].units[0].prerequisite_unit_ids = Some(vec!["u-dep".to_string()]);
    reloaded.bundle.sections[0].units[0].lessons[0]
        .prerequisite_lesson_ids
        .push("l-dep".to_string());
    let cloned_uid = reloaded
        .clone_unit(
            &reloaded.bundle.sections[0].id.clone(),
            &reloaded.bundle.sections[0].units[0].id.clone(),
        )
        .unwrap();
    let cloned_u = reloaded.bundle.sections[0]
        .units
        .iter()
        .find(|u| u.id == cloned_uid)
        .unwrap();
    assert_eq!(cloned_u.prerequisite_unit_ids, Some(Vec::new()));
    assert!(cloned_u.lessons[0].prerequisite_lesson_ids.is_empty());
}

#[test]
fn merge_validation_bulk_plan_skip_existing_and_undo_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let existing_sid = store.bundle.sections[0].id.clone();

    // Multi-section validate_section_for_merge recognizes existing prerequisiteSectionIds.
    let mut inc = store.bundle.sections[0].clone();
    inc.id = "sec-next".to_string();
    inc.name = "Next".to_string();
    inc.prerequisite_section_ids = Some(vec![existing_sid.clone()]);
    inc.units = vec![inc.units[0].clone_with_fresh_ids(Some("U Next".to_string()))];
    let errs = validate_section_for_merge(&store.bundle, &inc, false);
    assert!(errs.is_empty(), "expected no errors, got: {errs:?}");

    // plan_bulk_import with AppendAsNew accumulates taken IDs deterministically (`-2`, `-3`).
    let mut c1 = store.bundle.sections[0].clone();
    c1.id = existing_sid.clone();
    let c2 = c1.clone();
    let plan = plan_bulk_import(
        &store.bundle,
        &[c1.clone(), c2],
        ImportStrategy::AppendAsNew,
    );
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.total_errors(), 0);
    assert_eq!(
        plan.items[0].preview.target_section_id,
        format!("{existing_sid}-2")
    );
    assert_eq!(
        plan.items[1].preview.target_section_id,
        format!("{existing_sid}-3")
    );

    // SkipExisting performs 0 mutations and pushes 0 undo frames.
    store.max_undo = 3;
    let u0_id = store.bundle.sections[0].units[0].id.clone();
    store.add_unit(&existing_sid, "U Extra 1");
    store.add_unit(&existing_sid, "U Extra 2");
    let before_skip = store.bundle.clone();
    let skip_arg = store.bundle.sections[0].clone();
    let (_, sum) = apply_section_merge(&mut store, skip_arg, ImportStrategy::SkipExisting);
    assert_eq!(store.bundle, before_skip);
    assert_eq!(
        sum.lessons_skipped,
        store.bundle.sections[0].units[0].lessons.len()
    );

    // apply_bulk_import records 1 undo without calling store.undo() or corrupting earlier state.
    let imported = apply_bulk_import(
        &mut store,
        vec![inc.clone(), inc.clone()],
        ImportStrategy::AppendAsNew,
    );
    assert_eq!(imported.len(), 2);
    assert!(store.undo());
    assert_eq!(store.bundle, before_skip);
    // Old undo entries (from add_unit) must still be intact on stack!
    assert!(store.undo());
    assert_ne!(store.bundle.sections[0].units.last().unwrap().id, u0_id);
}

#[test]
fn health_guide_hygiene_spiral_boundary_and_listening_gaps() {
    let guide = build_preset_lesson("guide-pages", Some("导览课")).unwrap();
    let sec = Section {
        id: "sec-g".to_string(),
        name: "Guide Only".to_string(),
        level: Some("A1".to_string()),
        units: vec![Unit {
            id: "u-g".to_string(),
            name: "U1".to_string(),
            lessons: vec![guide],
            ..Default::default()
        }],
        ..Default::default()
    };
    let score = compute_section_quality_mean(&sec, &[]);
    assert!(score >= 0.75, "guide-only section scored too low: {score}");

    // Word-boundary spiral check: short <=2 char word `ev` must NOT match `kahve` / `evet` falsely,
    // and section-wide later unit DOES satisfy spiral for introduced word.
    let mut bundle = CourseBundle {
        vocab: vec![
            VocabEntry {
                id: "w-short".to_string(),
                term: "ev".to_string(),
                translation: "家".to_string(),
                ..Default::default()
            },
            VocabEntry {
                id: "w-long".to_string(),
                term: "kahve".to_string(),
                translation: "咖啡".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut intro = build_intro_lesson(&["w-short", "w-long"], Some("Intro"));
    // Add listenAndPick item missing transcript (has audioAsset).
    intro.content["subLessons"][0]["stages"][0]["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": "lp-1",
            "runtimeType": "listenAndPick",
            "prompt": "听音选词",
            "audioAsset": "media/tr/a.mp3",
            "options": ["ev", "kahve", "çay"],
            "correctIndex": 0
        }));
    let mut unit2_prac = build_practice_lesson(&[], Some("Prac2"));
    // Replace prac2 items so it contains `kahve` at word boundary AND `evet` (should NOT satisfy `ev`), without explicit wordId.
    unit2_prac.content["subLessons"][0]["stages"][0]["items"] = json!([{
        "id": "mc-p2",
        "runtimeType": "multipleChoice",
        "prompt": "Evet, bir kahve lütfen",
        "options": ["A", "B", "C"],
        "correctIndex": 0
    }]);
    bundle.sections.push(Section {
        id: "sec-s".to_string(),
        name: "Sec S".to_string(),
        level: Some("A1".to_string()),
        units: vec![
            Unit {
                id: "u1".to_string(),
                name: "U1".to_string(),
                lessons: vec![intro],
                ..Default::default()
            },
            Unit {
                id: "u2".to_string(),
                name: "U2".to_string(),
                lessons: vec![unit2_prac],
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let findings = audit_course(&bundle, 100);
    // `w-long` ("kahve") reinforced in u2 -> no spiral gap for u2; `w-short` ("ev") NOT matched inside `evet`!
    assert!(findings
        .iter()
        .any(|f| f.kind == "spiral_gap" && f.detail.contains("ev")));
    assert!(!findings
        .iter()
        .any(|f| f.kind == "spiral_gap" && f.detail.contains("kahve")));
    let tgap = findings
        .iter()
        .find(|f| f.kind == "listening_transcript_gap")
        .expect("expected transcript gap for listenAndPick");
    assert!(tgap.scope.contains_key("gaps"));
}

#[test]
fn csv_validation_empty_clearing_anki_media_and_dynamic_builders() {
    let tmp = tempfile::tempdir().unwrap();
    let vcsv = tmp.path().join("vocab.csv");
    std::fs::write(
        &vcsv,
        "id,term,translation,pronunciation,audioAsset,tags,pos,level\nw1,kahve,咖啡,,,,,\n",
    )
    .unwrap();
    let rows = import_vocab_csv(&vcsv).unwrap();
    let existing = vec![VocabEntry {
        id: "w1".to_string(),
        term: "kahve".to_string(),
        translation: "咖啡".to_string(),
        pronunciation: Some("old-pron".to_string()),
        level: Some("A1".to_string()),
        tags: vec!["food".to_string()],
        extra: {
            let mut m = std::collections::BTreeMap::new();
            m.insert("pos".to_string(), json!("noun"));
            m.insert("learningGoal".to_string(), json!("keep-goal"));
            m
        },
    }];
    let (merged, _) = merge_vocab_csv_rows(&existing, rows, false);
    assert_eq!(merged[0].pronunciation, None);
    assert_eq!(merged[0].level, None);
    assert!(merged[0].tags.is_empty());
    assert!(!merged[0].extra.contains_key("pos"));
    assert_eq!(
        merged[0].extra.get("learningGoal"),
        Some(&json!("keep-goal"))
    );

    // Invalid CEFR level rejected on CSV import.
    let bad_csv = tmp.path().join("bad.csv");
    std::fs::write(&bad_csv, "id,term,translation,level\nw2,su,水,Z9\n").unwrap();
    assert!(import_vocab_csv(&bad_csv).is_err());

    // Anki conversion extracts [sound:...] and <img> media refs & skips empty cards.
    let mut col = turna_course_core::anki_import::AnkiCollection::default();
    col.decks.insert(
        2,
        turna_course_core::anki_import::AnkiDeck {
            id: 2,
            name: "Turkish".to_string(),
            parent_id: 0,
            card_count: 2,
        },
    );
    col.media.insert("0".to_string(), "hi.mp3".to_string());
    col.media.insert("1".to_string(), "cup.png".to_string());
    col.notes.push(turna_course_core::anki_import::AnkiNote {
        id: 10,
        mid: 1,
        fields: vec![
            "Merhaba [sound:hi.mp3]".to_string(),
            "<img src=\"cup.png\">你好".to_string(),
        ],
        tags: String::new(),
    });
    col.notes.push(turna_course_core::anki_import::AnkiNote {
        id: 11,
        mid: 1,
        fields: vec!["EmptyBack".to_string(), "".to_string()],
        tags: String::new(),
    });
    col.cards.push(turna_course_core::anki_import::AnkiCard {
        id: 100,
        nid: 10,
        did: 2,
        ord: 0,
        queue: 0,
        due: 0,
        ivl: 0,
        factor: 0,
        reps: 0,
        lapses: 0,
    });
    col.cards.push(turna_course_core::anki_import::AnkiCard {
        id: 101,
        nid: 11,
        did: 2,
        ord: 0,
        queue: 0,
        due: 0,
        ivl: 0,
        factor: 0,
        reps: 0,
        lapses: 0,
    });
    let anki_secs = convert_apkg_to_sections(&col, "imp", 10);
    assert_eq!(anki_secs.len(), 1);
    let cards = &anki_secs[0].units[0].lessons;
    assert_eq!(cards.len(), 1);
    let item = &cards[0].content["stages"][0]["items"][0];
    assert_eq!(item["front"], "Merhaba");
    assert_eq!(item["audioAssets"], json!(["hi.mp3"]));
    assert_eq!(item["imageAssets"], json!(["cup.png"]));

    // Dynamic builders produce validator-clean lessons.
    let mut bundle = CourseBundle {
        vocab: vec![VocabEntry {
            id: "w-dyn".to_string(),
            term: "Merhaba".to_string(),
            translation: "你好".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let intro = build_intro_lesson(&["w-dyn"], None);
    let prac = build_practice_lesson(&["w-dyn"], None);
    let rev = build_review_lesson(&["w-dyn"], 2, 5, None);
    let sec_id = "sec-dyn".to_string();
    bundle.index.sections.push(SectionShell {
        id: sec_id.clone(),
        name: "Dyn".to_string(),
        file: format!("sections/{sec_id}.json"),
        ..Default::default()
    });
    bundle.sections.push(Section {
        id: sec_id,
        name: "Dyn".to_string(),
        level: Some("A1".to_string()),
        units: vec![Unit {
            id: "u-dyn".to_string(),
            name: "U1".to_string(),
            lessons: vec![intro, prac, rev],
            ..Default::default()
        }],
        ..Default::default()
    });
    let val = NativeCourseValidator.validate_bundle(&bundle);
    assert!(
        val.ok,
        "dynamic lessons failed validator: {:?}",
        val.problems
    );
}

#[test]
fn full_hierarchy_extra_fields_roundtrip_losslessly() {
    use serde_json::Value;
    use std::collections::BTreeMap;

    // Deterministic xorshift64 PRNG (zero extra dev-dependencies).
    struct Rng(u64);
    impl Rng {
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn gen_value(&mut self, depth: usize) -> Value {
            let tag = self.next_u64() % if depth >= 2 { 5 } else { 7 };
            match tag {
                0 => Value::Null,
                1 => Value::Bool(self.next_u64().is_multiple_of(2)),
                2 => json!((self.next_u64() % 100_000) as i64 - 50_000),
                3 => {
                    // Use exact representable decimal halves/quarters to keep JSON f64 roundtrip exact.
                    let q = (self.next_u64() % 400) as f64 / 4.0 - 50.0;
                    json!(q)
                }
                4 => {
                    let samples = [
                        "custom-value",
                        "Türkçe ğüşıöç İI",
                        "课程自定义扩展字段",
                        "with\nnewline\tand\"quotes\"",
                        "",
                    ];
                    let s = samples[(self.next_u64() as usize) % samples.len()];
                    json!(format!("{s}_{}", self.next_u64() % 997))
                }
                5 => {
                    let len = (self.next_u64() % 4) as usize;
                    Value::Array((0..len).map(|_| self.gen_value(depth + 1)).collect())
                }
                _ => {
                    let len = 1 + (self.next_u64() % 3) as usize;
                    let mut map = serde_json::Map::new();
                    for k in 0..len {
                        let key = format!("nested_{k}_{}", self.next_u64() % 97);
                        map.insert(key, self.gen_value(depth + 1));
                    }
                    Value::Object(map)
                }
            }
        }
        fn gen_extra_map(&mut self, prefix: &str, count: usize) -> BTreeMap<String, Value> {
            let mut m = BTreeMap::new();
            for i in 0..count {
                let key = format!("x_{prefix}_{i}_{}", self.next_u64() % 10_000);
                m.insert(key, self.gen_value(0));
            }
            m
        }
    }

    let mut rng = Rng(0x7052_4E41_2026_1213);
    for round in 0..200usize {
        let tmp = tempfile::tempdir().expect("tempdir");
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).expect("init");
        let mut store = CourseStore::new();
        store.load(tmp.path()).expect("initial load");

        // Ensure expressions & grammar_points are non-empty so their custom Deserialize paths execute.
        if store.bundle.expressions.is_empty() {
            store.bundle.expressions.push(ExpressionEntry {
                id: format!("e_rt_{round}"),
                term: "Günaydın".to_string(),
                translation: "早上好".to_string(),
                pronunciation: Some("gyu-nay-dun".to_string()),
                level: Some("A1".to_string()),
                tags: vec!["greeting".to_string()],
                extra: BTreeMap::new(),
            });
        }
        if store.bundle.grammar_points.is_empty() {
            store.bundle.grammar_points.push(GrammarPoint {
                id: format!("g_rt_{round}"),
                title: "元音和谐".to_string(),
                explanation: "前后元音匹配规则".to_string(),
                level: Some("A1".to_string()),
                ..Default::default()
            });
        }

        // Inject random unknown keys into ALL 11 `extra` layers + lesson.content.
        store.bundle.index.extra.extend(rng.gen_extra_map("idx", 3));
        for shell in &mut store.bundle.index.sections {
            shell.extra.extend(rng.gen_extra_map("shell", 2));
        }
        for sec in &mut store.bundle.sections {
            sec.extra.extend(rng.gen_extra_map("sec", 2));
            for unit in &mut sec.units {
                unit.extra.extend(rng.gen_extra_map("unit", 2));
                for lesson in &mut unit.lessons {
                    lesson.extra.extend(rng.gen_extra_map("lesson", 3));
                    lesson
                        .content
                        .insert(format!("x_content_{round}"), rng.gen_value(0));
                }
            }
        }
        for v in &mut store.bundle.vocab {
            v.extra.extend(rng.gen_extra_map("vocab", 2));
        }
        for e in &mut store.bundle.expressions {
            e.extra.extend(rng.gen_extra_map("expr", 2));
        }
        for g in &mut store.bundle.grammar_points {
            g.extra.extend(rng.gen_extra_map("grammar", 2));
        }
        store
            .bundle
            .vocab_extra
            .extend(rng.gen_extra_map("vocab_file", 2));
        store
            .bundle
            .expressions_extra
            .extend(rng.gen_extra_map("expr_file", 2));
        store
            .bundle
            .grammar_extra
            .extend(rng.gen_extra_map("grammar_file", 2));
        store.mark_content_mutated();

        let save1 = store.save_with_validator(&NativeCourseValidator);
        assert!(
            save1.ok,
            "round {round} save1 failed: {} ({:?})",
            save1.message, save1.errors
        );
        let expected_after_save1 = store.bundle.clone();

        let mut reloaded1 = CourseStore::new();
        reloaded1.load(tmp.path()).expect("reload1");
        assert_eq!(
            reloaded1.bundle, expected_after_save1,
            "round {round}: full bundle mismatch after save -> load"
        );

        // Incremental mutation on a single lesson + save must preserve all untouched extra maps.
        let sid = reloaded1.bundle.sections[0].id.clone();
        let uid = reloaded1.bundle.sections[0].units[0].id.clone();
        let lid = reloaded1.bundle.sections[0].units[0].lessons[0].id.clone();
        reloaded1.rename_lesson(&sid, &uid, &lid, format!("Roundtrip Renamed {round}"));
        let save2 = reloaded1.save_with_validator(&NativeCourseValidator);
        assert!(
            save2.ok,
            "round {round} incremental save2 failed: {}",
            save2.message
        );
        let expected_after_save2 = reloaded1.bundle.clone();

        let mut reloaded2 = CourseStore::new();
        reloaded2.load(tmp.path()).expect("reload2");
        assert_eq!(
            reloaded2.bundle, expected_after_save2,
            "round {round}: incremental save dropped or mutated extra fields"
        );
    }
}
