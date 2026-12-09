//! Expanded parity tests for `turna-experience`.

use serde_json::json;
use turna_course_core::{init_new_course, CourseStore, NativeCourseValidator, NewCourseConfig};
use turna_experience::*;

#[test]
fn experience_mode_from_str_and_presence_levels() {
    assert_eq!(ExperienceMode::from_str_id("0"), ExperienceMode::Observer);
    assert_eq!(ExperienceMode::from_str_id("observer"), ExperienceMode::Observer);
    assert_eq!(ExperienceMode::from_str_id("copilot"), ExperienceMode::Copilot);
    assert_eq!(ExperienceMode::from_str_id("2"), ExperienceMode::Active);
    assert_eq!(ExperienceMode::from_str_id("immersive"), ExperienceMode::Immersive);
    assert_eq!(ExperienceMode::Observer.presence_level(), 0);
    assert_eq!(ExperienceMode::Copilot.presence_level(), 1);
    assert_eq!(ExperienceMode::Active.presence_level(), 2);
    assert_eq!(ExperienceMode::Immersive.presence_level(), 3);
}

#[test]
fn policy_matrix_across_observer_copilot_active_and_immersive() {
    let mut active = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Active,
        ..Default::default()
    });
    assert!(matches!(
        active.evaluate("autopilot.soft", false, true, 0.0),
        PolicyDecision::AutoApply(_)
    ));
    assert!(matches!(
        active.evaluate("lesson.edit", false, true, 0.0),
        PolicyDecision::ConfirmRequired(_)
    ));

    let mut observer = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Observer,
        ..Default::default()
    });
    assert!(matches!(
        observer.evaluate("goal.merge", false, true, 0.0),
        PolicyDecision::Deny(_)
    ));
    assert!(matches!(
        observer.evaluate("validate", false, false, 0.0),
        PolicyDecision::Allow
    ));
}

#[test]
fn policy_feature_flags_gate_ocr_screenshot_voice_and_llm_intent() {
    let flags = ExperienceFeatureFlags {
        allow_ocr_skill: false,
        allow_screenshot_skill: false,
        allow_voice_skill: true,
        allow_llm_intent: false,
        ..ExperienceFeatureFlags::default()
    };
    let mut engine = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Copilot,
        daily_ai_budget_usd: 10.0,
        flags,
    });
    assert!(matches!(
        engine.evaluate("ocr.local", false, false, 0.0),
        PolicyDecision::Deny(_)
    ));
    assert!(matches!(
        engine.evaluate("screenshot.review", true, false, 0.0),
        PolicyDecision::Deny(_)
    ));
    assert!(matches!(
        engine.evaluate("voice.capture", false, false, 0.0),
        PolicyDecision::Allow
    ));
    assert!(matches!(
        engine.evaluate("intent.llm", true, false, 0.0),
        PolicyDecision::Deny(_)
    ));
}

#[test]
fn session_project_and_author_memory_roundtrip_and_caps() {
    let mut sm = SessionMemory::default();
    for i in 0..40 {
        sm.push_intent(&format!("intent-{i}"));
    }
    assert_eq!(sm.recent_intents.len(), 30);

    let tmp = tempfile::tempdir().unwrap();
    let mut pm = ProjectMemory::default();
    pm.add_convention("Use token sk-1234567890abcdef at C:\\Users\\Admin\\doc");
    pm.save(tmp.path()).unwrap();
    let loaded = ProjectMemory::load(tmp.path());
    assert_eq!(loaded.conventions.len(), 1);
    assert!(!loaded.conventions[0].contains("sk-1234567890abcdef"));
    assert!(!loaded.conventions[0].contains("Admin"));
}

#[test]
fn batch_patch_rolls_back_atomically_on_second_step_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let vid = store.bundle.vocab[0].id.clone();
    let old_term = store.bundle.vocab[0].term.clone();
    let batch = CoursePatch::BatchPatch {
        label: "atomic-test".to_string(),
        patches: vec![
            CoursePatch::FieldPatch {
                target_kind: "vocab".to_string(),
                target_id: vid,
                field: "term".to_string(),
                before: json!(old_term),
                after: json!("CHANGED"),
            },
            CoursePatch::FieldPatch {
                target_kind: "vocab".to_string(),
                target_id: "does-not-exist".to_string(),
                field: "term".to_string(),
                before: json!(""),
                after: json!("X"),
            },
        ],
    };
    assert!(batch.apply(&mut store.bundle).is_err());
    assert_eq!(store.bundle.vocab[0].term, old_term);
}

#[test]
fn focus_ring_resolves_priority_busy_over_ai_scope_over_pin_over_selection() {
    let mut bus = ContextBus::default();
    bus.update_focus("editor", Some("s1".into()), Some("u1".into()), Some("l1".into()));
    assert_eq!(bus.resolve_focus_priority(), ResolvedFocus::Selection("l1".into()));

    bus.pinned_node = Some("s1".into());
    assert_eq!(bus.resolve_focus_priority(), ResolvedFocus::Pin("s1".into()));

    bus.ai_scope_node = Some("u1".into());
    assert_eq!(bus.resolve_focus_priority(), ResolvedFocus::AiScope("u1".into()));

    bus.busy_node = Some("l2".into());
    assert_eq!(bus.resolve_focus_priority(), ResolvedFocus::Busy("l2".into()));
}

#[test]
fn circuit_breaker_burst_throttle_and_job_registry_lifecycle() {
    let mut bus = ContextBus::default();
    for _ in 0..6 {
        assert!(bus.allow_skill_call("skill.burst").is_ok());
    }
    // 7th call within 10s hits burst throttle
    assert!(bus.allow_skill_call("skill.burst").is_err());

    bus.register_job_full("j1", "AI Fill", Some("l1".into()), true);
    assert_eq!(bus.active_jobs_count(), 1);
    bus.update_job_progress("j1", 0.5, "50%");
    assert!(bus.request_cancel_job("j1"));
    assert!(bus.is_cancel_requested("j1"));
    bus.finish_job("j1", "done");
    assert_eq!(bus.active_jobs_count(), 0);
    bus.clear_finished_jobs();
    assert!(bus.jobs.is_empty());
}

#[test]
fn mute_modes_and_defer_persistence_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("defer.json");
    let mut bus = ContextBus::default();
    bus.attach_defer_store(p.clone());
    bus.mute_for_hours(2);
    assert!(bus.is_muted());

    let mut bus2 = ContextBus::default();
    bus2.attach_defer_store(p);
    assert!(bus2.is_muted());
    bus2.unmute();
    assert!(!bus2.is_muted());
}

#[test]
fn ocr_skill_and_screenshot_encoder_validate_inputs_cleanly() {
    let res = run_ocr_skill(std::path::Path::new("non_existent_image_12345.png"), "eng");
    assert!(!res.ok);
    assert!(res.error.is_some());

    assert!(encode_rgba_to_png_data_url(0, 0, &[]).is_err());
    assert!(encode_rgba_to_png_data_url(4, 4, &[0u8; 3]).is_err());
}

#[test]
fn pos_skill_stays_strictly_within_canonical_10_pos_tags() {
    let mut bundle = turna_course_core::CourseBundle::default();
    let make = |id: &str, term: &str, tr: &str, pos: Option<&str>| {
        let mut v = turna_course_core::VocabEntry {
            id: id.to_string(),
            term: term.to_string(),
            translation: tr.to_string(),
            ..Default::default()
        };
        if let Some(p) = pos {
            v.extra.insert("pos".to_string(), json!(p));
        }
        v
    };
    bundle.vocab.push(make("w1", "gelmek", "来", None));
    bundle.vocab.push(make("w2", "ve", "和", None));
    bundle.vocab.push(make("w3", "ben", "我", None));
    bundle.vocab.push(make("w4", "merhaba", "你好", None));
    bundle.vocab.push(make("w5", "iki", "二", None));
    bundle.vocab.push(make("w6", "bu", "这个", Some("particle")));

    let sugs = run_pos_skill(&bundle);
    for s in &sugs {
        assert!(
            turna_course_core::POS_TAGS.contains(&s.suggested_pos.as_str()),
            "POS suggestion `{}` is outside canonical 10-tag POS_TAGS",
            s.suggested_pos
        );
    }
    let by_id = |id: &str| {
        sugs.iter()
            .find(|s| s.word_id == id)
            .map(|s| s.suggested_pos.as_str())
    };
    assert_eq!(by_id("w1"), Some("verb"));
    assert_eq!(by_id("w2"), Some("conjunction"));
    assert_eq!(by_id("w3"), Some("pronoun"));
    assert_eq!(by_id("w4"), Some("interjection"));
    assert_eq!(by_id("w5"), Some("numeral"));
    assert_eq!(by_id("w6"), Some("determiner"));
}

#[test]
fn compare_sections_with_explicit_args_and_help_and_briefs() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let cmp = compare_sections_summary_args(&store, "1 2");
    assert!(cmp.contains("章节对比"));
    assert!(build_help_summary().contains("/why"));
    assert!(build_save_brief(&store, 2).contains("SaveBrief"));
    assert!(build_publish_brief(&store).contains("PublishBrief"));
    assert!(explain_validation_why(&store).contains("无校验"));
}

#[test]
fn suggest_commit_message_infers_scopes() {
    let msg = suggest_commit_message(&[
        "sections/s1.json".to_string(),
        "vocab.json".to_string(),
        "media/audio/a.mp3".to_string(),
    ]);
    assert!(msg.contains("sections+resources+media"));
    assert!(suggest_commit_message(&[]).contains("clean"));
}

#[test]
fn suggestion_context_surfaces_workshop_draft_ocr_and_multi_resource() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let bus = ContextBus::default();
    let policy = PolicyEngine::default();
    let ctx = SuggestionContext {
        workshop_unfinished_drafts: 1,
        workshop_image_attachments: 2,
        selected_resource_count: 3,
    };
    let sugs = compute_proactive_suggestions_with_ctx(&store, &bus, &policy, &ctx);
    assert!(sugs.iter().any(|s| s.id == "p1-workshop-unfinished"));
    assert!(sugs.iter().any(|s| s.id == "p2-workshop-ocr"));
    assert!(sugs.iter().any(|s| s.id == "p3-multi-resource-polish"));

    let active = active_suggestion_id_set(&store, &policy, &ctx);
    assert!(active.contains("p1-workshop-unfinished"));
}

#[test]
fn save_pipeline_and_goal_plan_with_narrow_pos_intent() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    store.bundle.vocab[0].extra.remove("pos");

    let plan = build_goal_plan("规范词性 POS", &store);
    assert!(plan
        .steps
        .iter()
        .any(|s| matches!(s.kind, GoalStepKind::NormalizeVocabPos) && s.selected));
    let preview = run_goal_in_sandbox(&store, &plan);
    assert!(preview.diff.modified_count() >= 1);

    let save = run_save_pipeline(&mut store, &NativeCourseValidator, true, true);
    assert!(save.ok);
    assert!(save.save_brief.is_some());
}

#[test]
fn all_49_canonical_slash_commands_parse_without_falling_back() {
    assert!(SLASH_COMMANDS.len() >= 49);
    let store = CourseStore::new();
    for (cmd, _desc) in SLASH_COMMANDS {
        let base = cmd.split_whitespace().next().unwrap_or(cmd);
        let input = match base {
            "/mode" => "/mode active".to_string(),
            "/goal" => "/goal 补全词汇词性".to_string(),
            "/edit" | "/ai-edit" | "/unit-edit" | "/item-rewrite" | "/outline" | "/screenshot"
            | "/jump" => format!("{base} test"),
            _ => base.to_string(),
        };
        let parsed = route_user_intent(&input, &store);
        assert!(
            !matches!(parsed, RoutedIntent::Unknown(_)),
            "slash command `{input}` (from `{cmd}`) fell back to Unknown"
        );
    }
}

#[test]
fn voice_transcript_clamps_to_500_chars_and_never_auto_submits() {
    let long = "a".repeat(800);
    let clamped = clamp_transcript(&long);
    assert_eq!(clamped.chars().count(), TRANSCRIPT_MAX_CHARS);
    assert!(VoiceStatus::Ready.label().contains("Enter"));
    assert!(!VoiceStatus::Unavailable.label().is_empty());
}

#[test]
fn outline_skill_builds_units_and_lessons_without_llm() {
    let text = "# 第一单元 问候\n- 自我介绍\n- 礼貌用语\n# 第二单元 饮食\n- 点菜";
    let units = parse_outline_text(text);
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].lessons.len(), 2);
    assert_eq!(units[1].lessons.len(), 1);
}

#[test]
fn policy_emergency_demote_drops_to_observer_and_logs_audit() {
    let mut engine = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Immersive,
        ..Default::default()
    });
    engine.emergency_demote();
    assert_eq!(engine.config.mode, ExperienceMode::Observer);
    assert!(!engine.recent_audit(10).is_empty());
}

#[test]
fn author_memory_persists_and_clears_profile_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("author_profile.json");
    let mut am = AuthorMemory::default();
    am.preferred_templates.insert("dialogue".to_string(), 3);
    am.slash_frequency.insert("/validate".to_string(), 5);
    am.save(&p).unwrap();

    let mut loaded = AuthorMemory::load(&p);
    assert_eq!(loaded.preferred_templates.get("dialogue"), Some(&3));
    loaded.clear_file(Some(&p)).unwrap();
    let cleared = AuthorMemory::load(&p);
    assert!(cleared.preferred_templates.is_empty());
}

#[test]
fn soft_autopilot_normalizes_pronunciation_and_cjk_quotes() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    store.bundle.vocab[0].term = "  “merhaba”  ".to_string();
    store.bundle.vocab[0].pronunciation = Some("  mer\u{00A0}ha  ba  ".to_string());

    let preview = preview_soft_autopilot(&store.bundle);
    assert!(preview.total_changes() >= 1);
    let applied = run_soft_autopilot(&mut store);
    assert!(applied.total_changes() >= 1);
    assert_eq!(store.bundle.vocab[0].term, "merhaba");
}
