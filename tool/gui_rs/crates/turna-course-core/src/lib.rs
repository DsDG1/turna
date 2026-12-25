pub mod anki_import;
#[cfg(test)]
mod cli_validator;
pub mod diff;
pub mod exchange;
pub mod grading;
pub mod health;
pub mod io;
pub mod media_service;
pub mod merge;
pub mod model;
pub mod native_validator;
pub mod pedagogy;
pub mod presets;
pub mod scaffold;
pub mod schema;
pub mod stats;
pub mod store;
pub mod validator;

pub use anki_import::{
    convert_apkg_to_sections, parse_apkg, strip_html, AnkiCard, AnkiCollection, AnkiDeck, AnkiNote,
    AnkiNotetype,
};
pub use diff::{diff_bundles, diff_sections, DiffKind, StructuralDiffEntry, StructuralDiffReport};
pub use exchange::{
    detect_duplicates, detect_term_conflicts, export_expressions_csv, export_grammar_csv,
    export_resource_pack, import_expressions_csv, import_grammar_csv, import_resource_pack,
    DuplicateTerm, ResourcePack, ResourcePackImportCounts, TermConflict,
};
pub use grading::{
    fold_turkish, matches_course_answer, matches_read_aloud_word, normalize_course_answer,
    sample_review_pool, score_read_aloud, ReadAloudScore, ReadAloudWordOutcome,
    K_READ_ALOUD_PASS_RATIO,
};
pub use health::{
    action_title, audit_course, audit_course_summary, audit_course_with_quality_means,
    build_repair_plan, compute_section_quality_mean, compute_section_quality_mean_with_roles,
    is_completion_finding, iter_lesson_interactions, HealthAuditSummary, HealthFinding,
    HealthSeverity, RepairStep,
};
pub use io::{
    clone_bundle_parallel, decode_utf8_or_gbk, export_vocab_csv, import_vocab_csv, is_course_dir,
    load_course, merge_vocab_csv_rows, parse_csv_tags, project_section_shells, write_files_to_dir,
    write_files_to_dir_fast, write_json_atomic, CourseError,
};
pub use media_service::{
    copy_into_course_media, find_workspace_or_repo_root, is_internal_media_uri, language_sound_dir,
    reject_unsafe_media_value, resolve_course_asset_path, safe_filename, CourseAssetResolver,
    MediaKind, ALLOWED_AUDIO_EXTENSIONS, ALLOWED_IMAGE_EXTENSIONS,
};
pub use merge::{
    apply_bulk_import, apply_lessons_into_unit, apply_section_merge, apply_units_into_section,
    build_section_merge_plan, extract_section_resources, merge_section_resources_into_bundle,
    parse_section_draft, plan_bulk_import, preview_section_merge, unique_suffixed_id,
    validate_section_for_merge, BulkImportItem, BulkImportPlan, ImportStrategy, LessonMergePlan,
    MergeItemAction, MergePreviewSummary, SectionMergePlan, UnitMergePlan,
};
pub use model::{
    value_contains_str, CourseBundle, CourseIndex, ExpressionEntry, GrammarPoint, ItemLocation,
    Lesson, ResourceKind, ResourceRefs, Section, SectionShell, Unit, VocabEntry,
};
pub use native_validator::NativeCourseValidator;
pub use pedagogy::{
    arrange_choice, build_vocab_role_map, distractor_rules_block, evaluate_lesson_pedagogy,
    evaluate_lesson_pedagogy_with_roles, is_valid_cefr_level, language_pack_block,
    level_guide_block, level_rule, pedagogy_prompt_block, phase_two_prompt_block,
    template_gradient_block, LevelRule, PedagogyFinding, VocabRoleMap,
};
pub use presets::{
    apply_preset_to_lesson, apply_preset_to_lesson_with_vocab, build_intro_lesson,
    build_practice_lesson, build_preset_lesson, build_preset_lesson_with_vocab,
    build_review_lesson, default_content_for_template, LessonPresetInfo, LESSON_PRESETS,
};
pub use scaffold::{init_new_course, NewCourseConfig};
pub use schema::{
    default_guide_block, default_guide_page, empty_dialogue_scene, empty_reading_passage,
    normalize_item, slugify, switch_runtime_type, switch_template, FieldKind, FieldSpec,
    InteractionType, ListeningPhaseType, TemplateType, ALLOWED_TAGS, GUIDE_BLOCK_TYPES,
    LESSON_TYPES, POS_TAGS,
};
pub use stats::{OverviewStats, SectionSummary};
pub use store::{humanize_problem, CourseStore, SaveResult};
pub use validator::{CourseValidator, NoopValidator, Problem, ProblemLevel, ValidationResult};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_validator::CourseCliValidator;
    use std::path::PathBuf;

    struct AlwaysFailValidator;
    impl CourseValidator for AlwaysFailValidator {
        fn validate(&self, _course_dir: &std::path::Path) -> ValidationResult {
            ValidationResult {
                ok: false,
                error_count: 1,
                problems: vec![Problem {
                    level: ProblemLevel::Error,
                    message: "simulated validation error".to_string(),
                    path: "sections/section1.json".to_string(),
                }],
            }
        }
        fn lint(&self, _course_dir: &std::path::Path) -> Vec<Problem> {
            Vec::new()
        }
    }

    fn repo_root() -> PathBuf {
        // crates/turna-course-core -> crates -> gui_rs -> tool -> Turna
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(4)
            .expect("repo root")
            .to_path_buf()
    }

    #[test]
    fn schema_has_all_17_interaction_types() {
        assert_eq!(InteractionType::ALL.len(), 17);
        for t in InteractionType::ALL {
            assert_eq!(InteractionType::from_str_opt(t.as_str()), Some(*t));
            let obj = t.default_item_json();
            assert_eq!(obj["runtimeType"], t.as_str());
        }
    }

    #[test]
    fn decode_utf8_bom_and_gbk() {
        let utf8_bom = b"\xEF\xBB\xBFhello,\xE4\xB8\xAD\xE6\x96\x87";
        assert_eq!(decode_utf8_or_gbk(utf8_bom).unwrap(), "hello,中文");
        // GBK bytes for "中文" = D6 D0 CE C4
        let gbk = b"\xD6\xD0\xCE\xC4";
        assert_eq!(decode_utf8_or_gbk(gbk).unwrap(), "中文");
    }

    #[test]
    fn load_real_nouveau_turkish_and_compute_stats() {
        let course_dir = repo_root().join("assets/courses/nouveau-turkish");
        if !course_dir.is_dir() {
            return;
        }
        let mut store = CourseStore::new();
        store.load(&course_dir).expect("load nouveau-turkish");
        assert!(store.is_loaded());
        assert!(!store.is_dirty());
        assert_eq!(store.bundle.index.language, "tr");
        assert!(!store.bundle.sections.is_empty());
        assert!(!store.bundle.vocab.is_empty());

        let stats = OverviewStats::compute(&store.bundle, &[]);
        assert_eq!(stats.section_count, store.bundle.sections.len());
        assert!(stats.lesson_count > 0);
        let md = stats.to_markdown(&store.bundle.index.language);
        assert!(md.contains("# 课程总览 (tr)"));
    }

    #[test]
    fn undo_redo_and_atomic_rollback_on_validation_failure() {
        let course_dir = repo_root().join("assets/courses/nouveau-turkish");
        if !course_dir.is_dir() {
            return;
        }
        // Copy real course into a temp directory so we never mutate repo files.
        let tmp = tempfile::tempdir().unwrap();
        let original = load_course(&course_dir).unwrap();
        write_files_to_dir(&original, tmp.path()).unwrap();

        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();
        let orig_sec_count = store.bundle.sections.len();

        let new_id = store.add_section("测试章节", Some("A1".to_string()));
        assert!(store.is_dirty());
        assert_eq!(store.bundle.sections.len(), orig_sec_count + 1);
        assert!(store.can_undo());

        assert!(store.undo());
        assert_eq!(store.bundle.sections.len(), orig_sec_count);
        assert!(store.can_redo());

        assert!(store.redo());
        assert_eq!(store.bundle.sections.len(), orig_sec_count + 1);
        assert!(store.bundle.sections.iter().any(|s| s.id == new_id));

        // Saving with a failing validator must leave disk untouched but keep the user's
        // in-memory edits so they can fix the validation errors and retry.
        let res = store.save_with_validator(&AlwaysFailValidator);
        assert!(!res.ok);
        assert_eq!(res.errors.len(), 1);
        assert_eq!(store.bundle.sections.len(), orig_sec_count + 1);
        assert!(store.is_dirty());
        assert!(store.bundle.sections.iter().any(|s| s.id == new_id));

        let on_disk = load_course(tmp.path()).unwrap();
        assert_eq!(on_disk.sections.len(), orig_sec_count);

        // A failed background save reconciliation also keeps the live in-memory edits.
        let before_bg = store.bundle.clone();
        let had_concurrent = store.apply_bg_save_result(
            store.revision(),
            false,
            false,
            before_bg.clone(),
            before_bg,
            res.errors.clone(),
        );
        assert!(!had_concurrent);
        assert_eq!(store.bundle.sections.len(), orig_sec_count + 1);
        assert!(store.is_dirty());
    }

    #[test]
    fn roundtrip_real_course_passes_course_cli_validate() {
        let root = repo_root();
        let course_dir = root.join("assets/courses/nouveau-turkish");
        let Some(validator) = CourseCliValidator::discover(Some(&root)) else {
            return;
        };
        if !course_dir.is_dir() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let original = load_course(&course_dir).unwrap();
        write_files_to_dir(&original, tmp.path()).unwrap();

        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();
        let res = store.save_with_validator(&validator);
        assert!(
            res.ok,
            "course_cli validate failed on lossless roundtrip: {:?} ({})",
            res.errors, res.message
        );
    }

    #[test]
    fn scaffold_creates_valid_course_and_passes_cli_validate() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = NewCourseConfig {
            display_name: "测试课程".to_string(),
            language: "tr".to_string(),
            source_language: "Chinese".to_string(),
            section_count: 2,
            lessons_per_unit: 2,
        };
        let bundle = init_new_course(tmp.path(), &cfg).unwrap();
        assert_eq!(bundle.sections.len(), 2);
        assert!(is_course_dir(tmp.path()));

        let root = repo_root();
        if let Some(validator) = CourseCliValidator::discover(Some(&root)) {
            let res = validator.validate(tmp.path());
            assert!(
                res.ok,
                "scaffold course failed validate: {:?}",
                res.problems
            );
        }
    }

    #[test]
    fn grading_turkish_folding_and_read_aloud_lcs() {
        assert_eq!(fold_turkish("İstanbul Işık hâlâ"), "istanbul işik hala");
        assert_eq!(
            normalize_course_answer("  Merhaba,  Dünya! "),
            "merhaba dünya"
        );
        assert!(matches_course_answer(
            "ISTANBUL!",
            "İstanbul",
            &[] as &[&str]
        ));
        assert!(matches_course_answer("selam", "Merhaba", &["Selam"]));
        assert!(!matches_course_answer("   ", "Merhaba", &[] as &[&str]));

        let score = score_read_aloud("Merhaba, nasılsınız bugün?", "merhaba nasilsiniz");
        assert!(score.passed);
        assert_eq!(score.words.len(), 3);
        assert!(score.words[0].matched);
        assert!(score.words[1].matched);
        assert!(!score.words[2].matched);

        // Number-to-Turkish word fuzzy match
        assert!(matches_read_aloud_word("bir", "1"));
        assert!(matches_read_aloud_word("merhaba", "merhab"));
    }

    #[test]
    fn health_audit_detects_empty_spiral_prereq_cycle_and_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        // Make one lesson empty so empty_lesson finding triggers
        bundle.sections[1].units[0].lessons[0].content.clear();
        // Introduce prerequisite cycle between section2-u1-l1 and section2-u1-l2
        bundle.sections[1].units[0].lessons[0].prerequisite_lesson_ids =
            vec!["section2-u1-l2".to_string()];
        bundle.sections[1].units[0].lessons[1].prerequisite_lesson_ids =
            vec!["section2-u1-l1".to_string()];
        // Duplicate term across vocab and expressions with conflicting translation
        bundle.expressions.push(ExpressionEntry {
            id: "e-dup".to_string(),
            term: "Merhaba".to_string(),
            translation: "打招呼".to_string(),
            ..Default::default()
        });

        let findings = audit_course(&bundle, 200);
        assert!(findings.iter().any(|f| f.kind == "empty_lesson"));
        assert!(findings.iter().any(|f| f.kind == "prereq_cycle"));
        assert!(findings.iter().any(|f| f.kind == "duplicate_term"));
        assert!(findings.iter().any(|f| f.kind == "term_conflict"));

        let plan = build_repair_plan(&findings, 20);
        assert!(!plan.is_empty());
        assert_eq!(plan[0].step_id, "step-01");
    }

    #[test]
    fn exchange_csv_and_resource_pack_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();

        let expr_csv = tmp.path().join("expr.csv");
        export_expressions_csv(&bundle.expressions, &expr_csv).unwrap();
        let (merged_e, touched_e) = import_expressions_csv(&bundle.expressions, &expr_csv).unwrap();
        assert_eq!(touched_e, bundle.expressions.len());
        assert_eq!(merged_e.len(), bundle.expressions.len());

        let gram_csv = tmp.path().join("gram.csv");
        export_grammar_csv(&bundle.grammar_points, &gram_csv).unwrap();
        let (merged_g, touched_g) = import_grammar_csv(&bundle.grammar_points, &gram_csv).unwrap();
        assert_eq!(touched_g, bundle.grammar_points.len());
        assert_eq!(merged_g.len(), bundle.grammar_points.len());

        let pack_path = tmp.path().join("pack.json");
        export_resource_pack(&bundle, &pack_path).unwrap();
        bundle.vocab.clear();
        let counts = import_resource_pack(&mut bundle, &pack_path, false).unwrap();
        assert_eq!(counts.vocab, 5);
        assert_eq!(counts.expressions, 0);
    }

    #[test]
    fn presets_build_all_known_templates() {
        let tmp = tempfile::tempdir().unwrap();
        let base = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let validator = NativeCourseValidator;
        for preset in LESSON_PRESETS {
            let lesson = build_preset_lesson(preset.id, Some("自定义名")).unwrap();
            assert_eq!(lesson.name, "自定义名");
            assert_eq!(lesson.template.as_deref(), Some(preset.template.as_str()));
            assert!(!lesson.is_empty());

            // Verify every single preset passes NativeCourseValidator when placed in a course!
            let mut bundle = base.clone();
            bundle.sections[0].units[0].lessons.push(lesson);
            let res = validator.validate_bundle(&bundle);
            assert!(
                res.ok,
                "preset `{}` failed NativeCourseValidator: {:?}",
                preset.id, res.problems
            );
        }
    }

    #[test]
    fn merge_idempotent_skip_and_append_as_new_with_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();
        let orig_sec = store.bundle.sections[0].clone();

        // MergeSkipExisting on identical section is a no-op (0 added, 0 replaced)
        let preview =
            preview_section_merge(&store.bundle, &orig_sec, ImportStrategy::MergeSkipExisting);
        assert!(!preview.will_create_section);
        assert_eq!(preview.lessons_added, 0);
        assert_eq!(preview.lessons_skipped, orig_sec.units[0].lessons.len());

        // AppendAsNew creates a new section with rewritten non-colliding IDs
        let orig_count = store.bundle.sections.len();
        let (new_sid, _) =
            apply_section_merge(&mut store, orig_sec.clone(), ImportStrategy::AppendAsNew);
        assert_ne!(new_sid, orig_sec.id);
        assert_eq!(store.bundle.sections.len(), orig_count + 1);
        assert!(store.undo());
        assert_eq!(store.bundle.sections.len(), orig_count);
    }

    #[test]
    fn native_validator_parity_with_course_cli_on_real_and_broken_fixtures() {
        let root = repo_root();
        let native = NativeCourseValidator;
        let cli_opt = CourseCliValidator::discover(Some(&root));

        // 1. Real course: assets/courses/nouveau-turkish
        let real_course = root.join("assets/courses/nouveau-turkish");
        if real_course.is_dir() {
            let nat_res = native.validate(&real_course);
            assert!(
                nat_res.ok,
                "NativeCourseValidator rejected real nouveau-turkish: {:?}",
                nat_res.problems
            );
            if let Some(ref cli) = cli_opt {
                let cli_res = cli.validate(&real_course);
                assert_eq!(
                    nat_res.ok, cli_res.ok,
                    "Parity mismatch on nouveau-turkish: native={:?} cli={:?}",
                    nat_res.problems, cli_res.problems
                );
            }
        }

        // 2. Clean scaffold course -> both must pass
        let tmp_ok = tempfile::tempdir().unwrap();
        let clean = init_new_course(tmp_ok.path(), &NewCourseConfig::default()).unwrap();
        assert!(native.validate(tmp_ok.path()).ok);
        if let Some(ref cli) = cli_opt {
            assert!(cli.validate(tmp_ok.path()).ok);
        }

        // 3. Broken fixtures -> both Native and CLI must reject
        type MutatorCase = (&'static str, Box<dyn Fn(&mut CourseBundle)>);
        let cases: Vec<MutatorCase> = vec![
            (
                "duplicate_lesson_id",
                Box::new(|b| {
                    let dup = b.sections[0].units[0].lessons[0].id.clone();
                    b.sections[1].units[0].lessons[0].id = dup;
                }),
            ),
            (
                "intro_without_sublessons",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content.clear();
                }),
            ),
            (
                "missing_word_id_ref",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]
                        ["items"][0]["wordId"] = serde_json::json!("w-does-not-exist");
                }),
            ),
            (
                "mcq_correct_index_out_of_range",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]
                        ["items"][1]["correctIndex"] = serde_json::json!(99);
                }),
            ),
            (
                "unknown_runtime_type",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]
                        ["items"][1]["runtimeType"] = serde_json::json!("nonExistentWidget");
                }),
            ),
        ];

        for (name, mutate) in cases {
            let mut broken = clean.clone();
            mutate(&mut broken);
            let tmp_bad = tempfile::tempdir().unwrap();
            write_files_to_dir(&broken, tmp_bad.path()).unwrap();
            let nat_res = native.validate(tmp_bad.path());
            assert!(
                !nat_res.ok,
                "Native validator missed broken fixture: {name}"
            );
            if let Some(ref cli) = cli_opt {
                let cli_res = cli.validate(tmp_bad.path());
                assert!(!cli_res.ok, "CLI validator missed broken fixture: {name}");
            }
        }
    }

    #[test]
    fn media_service_rejects_traversal_and_copies_safely() {
        assert!(reject_unsafe_media_value("../secret.png").is_err());
        assert!(reject_unsafe_media_value("https://evil.test/a.png").is_err());
        assert!(reject_unsafe_media_value("media/images/ok.png").is_ok());
        assert_eq!(safe_filename("hello world!.PNG"), "hello_world.png");

        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("sample.png");
        std::fs::write(&src, b"\x89PNG\r\n").unwrap();
        let rel =
            copy_into_course_media(tmp.path(), &src, MediaKind::Image, Some("images")).unwrap();
        assert_eq!(rel, "media/images/sample.png");
        assert!(tmp.path().join(&rel).is_file());
    }

    #[test]
    fn structural_diff_and_reparent_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        let s1 = store.bundle.sections[0].id.clone();
        let u1 = store.bundle.sections[0].units[0].id.clone();
        let l1 = store.bundle.sections[0].units[0].lessons[0].id.clone();
        let s2 = store.add_section("Sec 2", Some("A2".to_string()));
        let u2 = store.add_unit(&s2, "Unit 2").unwrap();

        let before_bundle = store.bundle.clone();
        assert!(store.reparent_lesson(&s1, &u1, &l1, &s2, &u2));
        let rep = diff_bundles(&before_bundle, &store.bundle);
        assert!(!rep.is_empty());
        assert!(store.undo());
        assert_eq!(store.bundle, before_bundle);
    }

    #[test]
    fn wave1_schema_image_recall_dictation_and_grammar_explanation_parity() {
        let ir = InteractionType::ImageRecall.default_item_json();
        assert!(ir.get("imageAssets").is_some());
        assert!(ir.get("answerText").is_some());
        assert!(ir.get("imageAsset").is_none());

        let dc = InteractionType::Dictation.default_item_json();
        assert!(dc.get("audioAssets").is_some());
        assert!(dc.get("expected").is_some());
        assert!(dc.get("audioAsset").is_none());

        // GrammarPoint must serialize `explanation`, NOT inject `summary: ""`.
        let gp = GrammarPoint {
            id: "g-1".to_string(),
            title: "Vowel Harmony".to_string(),
            explanation: "Front vs back vowels".to_string(),
            example_expression_ids: vec!["e-1".to_string()],
            ..Default::default()
        };
        let v = serde_json::to_value(&gp).unwrap();
        assert_eq!(v["explanation"], "Front vs back vowels");
        assert!(v.get("summary").is_none());
        assert_eq!(v["exampleExpressionIds"][0], "e-1");

        // Legacy `summary` still deserializes into `explanation`.
        let legacy: GrammarPoint =
            serde_json::from_value(serde_json::json!({"id":"g-2","title":"T","summary":"Old"}))
                .unwrap();
        assert_eq!(legacy.explanation, "Old");
    }

    #[test]
    fn wave1_clone_lesson_regenerates_all_nested_ids_and_remaps_dialogue() {
        let mut store = CourseStore::new();
        let tmp = tempfile::tempdir().unwrap();
        init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        store.load(tmp.path()).unwrap();

        let s1 = store.bundle.sections[0].id.clone();
        let u1 = store.bundle.sections[0].units[0].id.clone();
        let dlg_id = store
            .add_lesson_from_preset(&s1, &u1, "dialogue-scene", Some("对话课"))
            .unwrap();
        let cloned_id = store.clone_lesson(&s1, &u1, &dlg_id).unwrap();
        assert_ne!(dlg_id, cloned_id);

        let orig = store.bundle.sections[0].units[0]
            .lessons
            .iter()
            .find(|l| l.id == dlg_id)
            .unwrap();
        let copy = store.bundle.sections[0].units[0]
            .lessons
            .iter()
            .find(|l| l.id == cloned_id)
            .unwrap();

        assert_ne!(
            orig.content["dialogueScene"]["id"],
            copy.content["dialogueScene"]["id"]
        );
        assert_ne!(
            orig.content["stages"][0]["id"],
            copy.content["stages"][0]["id"]
        );
        assert_ne!(
            orig.content["stages"][0]["items"][0]["id"],
            copy.content["stages"][0]["items"][0]["id"]
        );
        // Remapped turn.interactionId must point to the cloned stage item ID and pass native validate!
        let new_item0 = copy.content["stages"][0]["items"][0]["id"]
            .as_str()
            .unwrap();
        let turn1_ref = copy.content["dialogueScene"]["turns"][1]["interactionId"]
            .as_str()
            .unwrap();
        assert_eq!(new_item0, turn1_ref);

        let val = NativeCourseValidator.validate_bundle(&store.bundle);
        assert!(
            val.ok,
            "Cloned dialogue lesson failed validation: {:?}",
            val.problems
        );
    }

    #[test]
    fn wave1_all_presets_pass_native_and_cli_validate() {
        let tmp = tempfile::tempdir().unwrap();
        init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();
        let s1 = store.bundle.sections[0].id.clone();
        let u1 = store.bundle.sections[0].units[0].id.clone();
        for p in LESSON_PRESETS {
            store.add_lesson_from_preset(&s1, &u1, p.id, None).unwrap();
        }
        let native = NativeCourseValidator;
        let save_res = store.save_with_validator(&native);
        assert!(
            save_res.ok,
            "Presets failed native validation: {:?}",
            save_res.errors
        );
        if let Some(cli) = CourseCliValidator::discover(Some(&repo_root())) {
            let cli_res = cli.validate(tmp.path());
            assert!(
                cli_res.ok,
                "Presets failed course_cli validation: {:?}",
                cli_res.problems
            );
        }
    }

    #[test]
    fn wave1_anki_apkg_parse_and_convert_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("collection.anki2");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE col (decks TEXT, models TEXT);
                 CREATE TABLE notes (id INTEGER PRIMARY KEY, mid INTEGER, flds TEXT, tags TEXT);
                 CREATE TABLE cards (id INTEGER PRIMARY KEY, nid INTEGER, did INTEGER, ord INTEGER, queue INTEGER, due INTEGER, ivl INTEGER, factor INTEGER, reps INTEGER, lapses INTEGER);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO col (decks, models) VALUES (?1, ?2)",
                (
                    r#"{"10":{"id":10,"name":"Turkish::Basics"}}"#,
                    r#"{"100":{"id":100,"name":"Basic","type":0,"flds":[{"name":"Front"},{"name":"Back"}],"tmpls":[{"name":"Card 1"}]}}"#,
                ),
            )
            .unwrap();
            conn.execute(
                "INSERT INTO notes VALUES (1, 100, ?1, 'tr')",
                ("<b>Merhaba</b>\x1fHello<br/>你好",),
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cards VALUES (1000, 1, 10, 0, 0, 0, 0, 2500, 0, 0)",
                (),
            )
            .unwrap();
        }
        let apkg_path = tmp.path().join("sample.apkg");
        {
            use std::io::Write;
            let f = std::fs::File::create(&apkg_path).unwrap();
            let mut zip = zip::ZipWriter::new(f);
            zip.start_file("collection.anki2", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&std::fs::read(&db_path).unwrap()).unwrap();
            zip.finish().unwrap();
        }
        let col = parse_apkg(&apkg_path).unwrap();
        assert_eq!(col.notes.len(), 1);
        assert_eq!(col.cards.len(), 1);
        let sections = convert_apkg_to_sections(&col, "test1", 20);
        assert_eq!(sections.len(), 1);
        let item = &sections[0].units[0].lessons[0].content["stages"][0]["items"][0];
        assert_eq!(item["runtimeType"], "ankiCard");
        assert_eq!(item["front"], "Merhaba");
        assert_eq!(item["back"], "Hello\n你好");
    }

    #[test]
    fn wave1_media_uri_and_sample_review_pool() {
        assert!(reject_unsafe_media_value("anki://media/1.mp3").is_ok());
        assert!(reject_unsafe_media_value("turnapack://media/2.png").is_ok());
        let items: Vec<serde_json::Value> = (0..10)
            .map(|i| {
                serde_json::json!({
                    "id": format!("i-{i}"),
                    "runtimeType": if i % 2 == 0 { "multipleChoice" } else { "fillBlank" }
                })
            })
            .collect();
        let policy = serde_json::json!({
            "minItems": 4,
            "maxItems": 6,
            "typeWeights": { "fillBlank": 3.0, "multipleChoice": 1.0 }
        });
        let sampled_a = sample_review_pool(&items, Some(&policy), Some(12345));
        let sampled_b = sample_review_pool(&items, Some(&policy), Some(12345));
        assert_eq!(sampled_a, sampled_b);
        assert!((4..=6).contains(&sampled_a.len()));
    }

    #[test]
    fn wave2_native_validator_parity_on_extended_broken_fixtures() {
        let tmp_ok = tempfile::tempdir().unwrap();
        let clean = init_new_course(tmp_ok.path(), &NewCourseConfig::default()).unwrap();
        let native = NativeCourseValidator;
        let cli_opt = CourseCliValidator::discover(Some(&repo_root()));

        type MutatorCase = (&'static str, Box<dyn Fn(&mut CourseBundle)>);
        let cases: Vec<MutatorCase> = vec![
            (
                "guide_block_missing_body",
                Box::new(|b| {
                    let mut g = build_preset_lesson("guide-pages", None).unwrap();
                    g.content["pages"][0]["blocks"][0]["body"] = serde_json::json!("");
                    b.sections[0].units[0].lessons.push(g);
                }),
            ),
            (
                "guide_block_unknown_runtime_type",
                Box::new(|b| {
                    let mut g = build_preset_lesson("guide-pages", None).unwrap();
                    g.content["pages"][0]["blocks"][0]["runtimeType"] = serde_json::json!("bogus");
                    b.sections[0].units[0].lessons.push(g);
                }),
            ),
            (
                "dialogue_turn_order_mismatch",
                Box::new(|b| {
                    let mut d = build_preset_lesson("dialogue-scene", None).unwrap();
                    let t1 = d.content["dialogueScene"]["turns"][1]["interactionId"].clone();
                    let t3 = d.content["dialogueScene"]["turns"][3]["interactionId"].clone();
                    d.content["dialogueScene"]["turns"][1]["interactionId"] = t3;
                    d.content["dialogueScene"]["turns"][3]["interactionId"] = t1;
                    b.sections[0].units[0].lessons.push(d);
                }),
            ),
            (
                "review_policy_exceeds_pool",
                Box::new(|b| {
                    let mut r = build_preset_lesson("mastery-mix", None).unwrap();
                    r.template = Some("review".to_string());
                    r.content.insert(
                        "reviewPolicy".to_string(),
                        serde_json::json!({"minItems": 2, "maxItems": 99}),
                    );
                    b.sections[0].units[0].lessons.push(r);
                }),
            ),
            (
                "multiselect_fewer_than_min",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]
                        ["items"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({
                            "id": "ms-bad",
                            "runtimeType": "multiSelect",
                            "prompt": "Pick 2",
                            "options": ["A", "B", "C"],
                            "correctIndices": [0],
                            "minSelections": 2,
                            "maxSelections": 3
                        }));
                }),
            ),
            (
                "reading_passage_missing_word_id",
                Box::new(|b| {
                    let mut rd = build_preset_lesson("reading-3q", None).unwrap();
                    rd.content["readingPassage"]["linkedWordIds"] =
                        serde_json::json!(["w-nonexistent-999"]);
                    b.sections[0].units[0].lessons.push(rd);
                }),
            ),
            (
                "optional_field_wrong_type_allow_js",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]
                        ["items"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({
                            "id": "ah-bad",
                            "runtimeType": "ankiHtmlCard",
                            "frontHtml": "<p>F</p>",
                            "backHtml": "<p>B</p>",
                            "css": "",
                            "mediaBasePath": "",
                            "allowJs": "yes"
                        }));
                }),
            ),
            (
                "legacy_correct_answer_rejected",
                Box::new(|b| {
                    b.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"][0]
                        ["items"][1]["correctAnswer"] = serde_json::json!("Merhaba");
                }),
            ),
            (
                "reorder_accepted_answer_token_mismatch",
                Box::new(|b| {
                    let mut p = build_preset_lesson("practice-mix", None).unwrap();
                    p.content["subLessons"][0]["stages"][0]["items"][3]["acceptedAnswers"] =
                        serde_json::json!(["Merhaba wrongtoken"]);
                    b.sections[0].units[0].lessons.push(p);
                }),
            ),
        ];

        for (name, mutate) in cases {
            let mut broken = clean.clone();
            mutate(&mut broken);
            let tmp_bad = tempfile::tempdir().unwrap();
            write_files_to_dir(&broken, tmp_bad.path()).unwrap();
            let nat_res = native.validate(tmp_bad.path());
            assert!(
                !nat_res.ok,
                "Native validator missed extended fixture: {name}"
            );
            if let Some(ref cli) = cli_opt {
                let cli_res = cli.validate(tmp_bad.path());
                assert!(!cli_res.ok, "CLI validator missed extended fixture: {name}");
            }
        }

        // Verify lint detects non-listening audioAsset error + unknown pos warning + pedagogy
        let mut lint_bundle = clean.clone();
        lint_bundle.vocab[0]
            .extra
            .insert("pos".to_string(), serde_json::json!("bogus_pos"));
        let lint_problems = native.lint_bundle(&lint_bundle);
        assert!(
            lint_problems
                .iter()
                .any(|p| p.message.contains("unknown pos")),
            "Expected unknown pos lint warning, got: {:?}",
            lint_problems
        );
    }
}
