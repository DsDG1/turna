//! Expanded parity tests for `turna-experience` (Option B Full Functional Parity).

use serde_json::json;
use turna_course_core::{
    build_preset_lesson, init_new_course, CourseStore, ExpressionEntry, GrammarPoint,
    NativeCourseValidator, NewCourseConfig, Problem, ProblemLevel, TemplateType, VocabEntry,
};
use turna_experience::*;

#[test]
fn experience_mode_from_str_and_presence_levels() {
    assert_eq!(ExperienceMode::from_str_id("0"), ExperienceMode::Observer);
    assert_eq!(
        ExperienceMode::from_str_id("observer"),
        ExperienceMode::Observer
    );
    assert_eq!(
        ExperienceMode::from_str_id("copilot"),
        ExperienceMode::Copilot
    );
    assert_eq!(ExperienceMode::from_str_id("2"), ExperienceMode::Active);
    assert_eq!(
        ExperienceMode::from_str_id("immersive"),
        ExperienceMode::Immersive
    );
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
fn policy_active_bundle_new_flags_and_immersive_silent_drive() {
    // New feature flags default to true even when deserialized from legacy `{}` JSON
    let legacy: ExperienceFeatureFlags = serde_json::from_str("{}").unwrap();
    assert!(legacy.immersive_full_auto);
    assert!(legacy.immersive_opaque);
    assert!(legacy.preview_fix_suggest);

    // Active mode bundle implicitly enables soft/ambient_live/defer_resurface/campaign_auto
    // without mutating saved checkboxes!
    let saved_off = ExperienceFeatureFlags {
        soft_autopilot_on_save: false,
        ambient_banner: false,
        proactive_suggestions: false,
        ..ExperienceFeatureFlags::default()
    };
    let mut active = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Active,
        daily_ai_budget_usd: 2.0,
        flags: saved_off.clone(),
    });
    let eff = active.effective_flags();
    assert!(eff.is_active_bundle);
    assert!(eff.soft_autopilot_on_save);
    assert!(eff.ambient_live);
    assert!(eff.defer_resurface);
    assert!(eff.campaign_auto);
    // Saved checkboxes must remain untouched!
    assert!(!active.config.flags.soft_autopilot_on_save);
    assert!(!active.config.flags.ambient_banner);
    assert!(!active.config.flags.proactive_suggestions);
    // Active mode still allows soft autopilot via effective_flags
    assert!(matches!(
        active.evaluate("autopilot.soft", false, true, 0.0),
        PolicyDecision::AutoApply(_)
    ));
    assert!(!active.can_silent_drive("autopilot.soft"));

    // Observer zeroes everything
    let obs = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Observer,
        ..Default::default()
    });
    let obs_eff = obs.effective_flags();
    assert!(obs_eff.is_observer);
    assert!(!obs_eff.soft_autopilot_on_save);
    assert!(!obs_eff.ambient_live);
    assert!(!obs_eff.campaign_auto);
    assert!(!obs_eff.preview_fix_suggest);
    assert!(!obs.can_silent_drive("lesson.fill_empty"));

    // Immersive silent drive respects SILENT_DRIVE_ALLOWLIST, Set B/C, and immersive_full_auto
    let mut imm = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Immersive,
        ..Default::default()
    });
    for allowed in SILENT_DRIVE_ALLOWLIST {
        assert!(
            imm.can_silent_drive(allowed),
            "expected `{allowed}` in SILENT_DRIVE_ALLOWLIST to be allowed in Immersive"
        );
    }
    assert!(!imm.can_silent_drive("git.force_push"));
    assert!(!imm.can_silent_drive("goal.merge"));
    assert!(!imm.can_silent_drive("section.delete"));
    assert!(!imm.can_silent_drive("unknown.skill"));

    imm.config.flags.immersive_full_auto = false;
    assert!(!imm.can_silent_drive("lesson.fill_empty"));
    assert!(matches!(
        imm.evaluate("autopilot.soft", false, true, 0.0),
        PolicyDecision::ConfirmRequired(_)
    ));
}

#[test]
fn policy_emergency_demote_drops_to_copilot_and_logs_audit() {
    let mut engine = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Immersive,
        ..Default::default()
    });
    let PolicyDecision::AutoApply(tok) = engine.evaluate("autopilot.soft", false, true, 0.0) else {
        panic!("expected AutoApply token before demote");
    };
    let msg = engine.emergency_demote();
    assert!(msg.contains("Copilot"));
    assert_eq!(engine.config.mode, ExperienceMode::Copilot);
    assert!(engine.config.flags.dangerous_skill_lock);
    assert!(
        !engine.consume_token(&tok),
        "tokens must be revoked on demote"
    );
    assert!(!engine.recent_audit(10).is_empty());
}

#[test]
fn session_project_and_author_memory_roundtrip_and_caps() {
    let mut sm = SessionMemory::default();
    for i in 0..40 {
        sm.push_intent(&format!("intent-{i}"));
    }
    assert_eq!(sm.recent_intents.len(), 30);
    sm.push_rejected("sug-1");
    sm.push_focus("sec-1");
    sm.clear();
    assert!(sm.recent_intents.is_empty());
    assert!(sm.rejected_suggestion_ids.is_empty());
    assert!(sm.focus_trace.is_empty());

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
fn memory_data_root_persistence_legacy_migration_and_style_hints() {
    let tmp = tempfile::tempdir().unwrap();
    let data_root = tmp.path().join("app_data");
    let course_a = tmp.path().join("course_a");
    let course_b = tmp.path().join("course_b");
    std::fs::create_dir_all(&course_a).unwrap();
    std::fs::create_dir_all(&course_b).unwrap();

    // 1. Pre-seed a legacy `<course_a>/.experience_memory.json`
    let mut legacy_pm = ProjectMemory::default();
    legacy_pm.add_convention("Legacy note from git dir");
    legacy_pm.save(&course_a).unwrap();
    assert!(ProjectMemory::file_path(&course_a).exists());

    // 2. Attach via MemoryStore::with_data_root -> migrates to `<data_root>/experience_memory/project_<hash>.json`
    let mut store = MemoryStore::with_data_root(data_root.clone());
    store.attach_course(&course_a, true);
    assert_eq!(store.project.conventions, vec!["Legacy note from git dir"]);
    let migrated_path = store.project_memory_path().unwrap();
    assert!(migrated_path.starts_with(data_root.join("experience_memory")));
    assert!(migrated_path.exists());

    // 3. Record R-07 lesson style hints & Author style_hints / language_prefs
    store.record_lesson_style("l-1", "多用生活化例句", true);
    store.record_lesson_style("l-1", "使用 Bearer secret1234567890", true);
    assert_eq!(store.get_lesson_style_hints("l-1").len(), 2);
    assert!(!store.get_lesson_style_hints("l-1")[1].contains("secret1234567890"));

    store.record_author_style("简洁中文释义", true);
    store.set_language_pref("tr", "spoken", true);

    // 4. Switching to course_b clears ephemeral SessionMemory and NEVER creates `.experience_memory.json` in course_b
    store.session.push_intent("/health");
    assert_eq!(store.session.recent_intents.len(), 1);
    store.attach_course(&course_b, true);
    assert!(
        store.session.recent_intents.is_empty(),
        "switching course must clear SessionMemory"
    );
    store.project.add_convention("Course B convention");
    store.save_project(true);
    assert!(
        !ProjectMemory::file_path(&course_b).exists(),
        "MemoryStore must NEVER write `.experience_memory.json` into git-tracked course_dir"
    );
    assert!(store.project_memory_path().unwrap().exists());

    // 5. Reload via backward-compatible `with_author_path` (derives data_root from parent)
    let mut reloaded = MemoryStore::with_author_path(data_root.join("author_profile.json"));
    assert_eq!(reloaded.author.style_hints, vec!["简洁中文释义"]);
    assert_eq!(
        reloaded.author.language_prefs.get("tr").map(String::as_str),
        Some("spoken")
    );
    reloaded.attach_course(&course_a, true);
    assert_eq!(reloaded.get_lesson_style_hints("l-1").len(), 2);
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
fn patch_supports_unit_lesson_typed_json_immutable_ids_and_diff_helpers() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    let sec_id = store.bundle.sections[0].id.clone();
    let unit_id = store.bundle.sections[0].units[0].id.clone();
    let lesson_id = store.bundle.sections[0].units[0].lessons[0].id.clone();
    let vid = store.bundle.vocab[0].id.clone();

    // 1. FieldPatch rejects `id` mutation
    let bad_id = CoursePatch::FieldPatch {
        target_kind: "lesson".to_string(),
        target_id: lesson_id.clone(),
        field: "id".to_string(),
        before: json!(lesson_id),
        after: json!("hacked-id"),
    };
    assert!(bad_id.apply(&mut store.bundle).is_err());

    // 2. FieldPatch on `unit` and `lesson` + non-string JSON types (arrays/bools/numbers)
    let p_unit = CoursePatch::FieldPatch {
        target_kind: "unit".to_string(),
        target_id: unit_id.clone(),
        field: "name".to_string(),
        before: json!(store.bundle.sections[0].units[0].name),
        after: json!("新单元标题"),
    };
    p_unit.apply(&mut store.bundle).unwrap();
    assert_eq!(store.bundle.sections[0].units[0].name, "新单元标题");

    let p_lesson_prereqs = CoursePatch::FieldPatch {
        target_kind: "lesson".to_string(),
        target_id: lesson_id.clone(),
        field: "prerequisiteLessonIds".to_string(),
        before: json!([]),
        after: json!(["l-prev-1", "l-prev-2"]),
    };
    p_lesson_prereqs.apply(&mut store.bundle).unwrap();
    assert_eq!(
        store.bundle.sections[0].units[0].lessons[0].prerequisite_lesson_ids,
        vec!["l-prev-1", "l-prev-2"]
    );
    assert!(!field_diff_lines(&p_lesson_prereqs).is_empty());

    let p_tags = CoursePatch::FieldPatch {
        target_kind: "vocab".to_string(),
        target_id: vid.clone(),
        field: "tags".to_string(),
        before: json!(store.bundle.vocab[0].tags),
        after: json!(["greeting", "noun"]),
    };
    p_tags.apply(&mut store.bundle).unwrap();
    assert_eq!(store.bundle.vocab[0].tags, vec!["greeting", "noun"]);

    let p_num = CoursePatch::FieldPatch {
        target_kind: "vocab".to_string(),
        target_id: vid.clone(),
        field: "frequencyRank".to_string(),
        before: json!(null),
        after: json!(42),
    };
    p_num.apply(&mut store.bundle).unwrap();
    assert_eq!(
        store.bundle.vocab[0].extra.get("frequencyRank"),
        Some(&json!(42))
    );
    p_num.revert(&mut store.bundle).unwrap();
    assert!(!store.bundle.vocab[0].extra.contains_key("frequencyRank"));

    let p_bool = CoursePatch::FieldPatch {
        target_kind: "lesson".to_string(),
        target_id: lesson_id.clone(),
        field: "featured".to_string(),
        before: json!(null),
        after: json!(true),
    };
    p_bool.apply(&mut store.bundle).unwrap();
    assert_eq!(
        store.bundle.sections[0].units[0].lessons[0]
            .extra
            .get("featured"),
        Some(&json!(true))
    );

    // 3. ItemPatch locates by immutable `item_id` first even if `item_index` is stale,
    //    and strictly preserves existing item `id` even when `after` carries a different id!
    let target_item_before = store.bundle.sections[0].units[0].lessons[0].content["subLessons"][0]
        ["stages"][0]["items"][1]
        .clone();
    let real_item_id = target_item_before["id"].as_str().unwrap().to_string();
    let mut tampered_after = target_item_before.clone();
    tampered_after["id"] = json!("WRONG-ID");
    tampered_after["prompt"] = json!("修改后的题干");

    let item_patch = CoursePatch::ItemPatch {
        section_id: sec_id.clone(),
        unit_id: unit_id.clone(),
        lesson_id: lesson_id.clone(),
        item_index: 0, // intentionally wrong index to verify `item_id` lookup wins!
        item_id: Some(real_item_id.clone()),
        before: target_item_before,
        after: tampered_after,
    };
    let diff_lines = field_diff_lines(&item_patch);
    assert!(diff_lines.iter().any(|l| l.starts_with("prompt:")));
    assert!(!diff_lines.iter().any(|l| l.starts_with("id:")));

    item_patch.apply(&mut store.bundle).unwrap();
    let updated_item = &store.bundle.sections[0].units[0].lessons[0].content["subLessons"][0]
        ["stages"][0]["items"][1];
    assert_eq!(updated_item["id"].as_str(), Some(real_item_id.as_str()));
    assert_eq!(updated_item["prompt"].as_str(), Some("修改后的题干"));

    // 4. LessonPatch & SectionPatch enforce immutable IDs and `lesson_patches_from_section_diff` extracts changes
    let sec_before = store.bundle.sections[0].clone();
    let mut sec_after = sec_before.clone();
    sec_after.id = "TAMPERED-SEC".to_string();
    sec_after.units[0].lessons[0].name = "修改后课时名".to_string();
    let lpatches = lesson_patches_from_section_diff(&sec_before, &sec_after);
    assert_eq!(lpatches.len(), 1);

    let sec_patch = CoursePatch::SectionPatch {
        section_id: sec_id.clone(),
        before: sec_before,
        after: sec_after,
    };
    sec_patch.apply(&mut store.bundle).unwrap();
    assert_eq!(store.bundle.sections[0].id, sec_id);
    assert_eq!(
        store.bundle.sections[0].units[0].lessons[0].name,
        "修改后课时名"
    );
}

#[test]
fn focus_ring_resolves_priority_busy_over_ai_scope_over_pin_over_selection() {
    let mut bus = ContextBus::default();
    bus.update_focus(
        "editor",
        Some("s1".into()),
        Some("u1".into()),
        Some("l1".into()),
    );
    assert_eq!(
        bus.resolve_focus_priority(),
        ResolvedFocus::Selection("l1".into())
    );

    bus.pinned_node = Some("s1".into());
    assert_eq!(
        bus.resolve_focus_priority(),
        ResolvedFocus::Pin("s1".into())
    );

    bus.ai_scope_node = Some("u1".into());
    assert_eq!(
        bus.resolve_focus_priority(),
        ResolvedFocus::AiScope("u1".into())
    );

    bus.busy_node = Some("l2".into());
    assert_eq!(
        bus.resolve_focus_priority(),
        ResolvedFocus::Busy("l2".into())
    );
}

#[test]
fn circuit_breaker_half_open_single_probe_timeline_metrics_eta_and_precog() {
    let mut bus = ContextBus::default();
    // 1. HalfOpen single-probe lock
    for _ in 0..3 {
        bus.record_skill_failure("skill.recover");
    }
    assert_eq!(bus.circuit_state("skill.recover"), CircuitState::Open);
    bus.force_half_open("skill.recover");
    assert_eq!(bus.circuit_state("skill.recover"), CircuitState::HalfOpen);
    assert!(bus.allow_skill_call("skill.recover").is_ok());
    assert!(bus.is_half_open_in_flight("skill.recover"));
    // Second concurrent probe MUST be blocked while first is in flight!
    assert!(bus.allow_skill_call("skill.recover").is_err());
    // Completion clears probe lock (success -> Closed)
    bus.record_skill_success("skill.recover");
    assert_eq!(bus.circuit_state("skill.recover"), CircuitState::Closed);
    assert!(!bus.is_half_open_in_flight("skill.recover"));

    // 2. Burst throttle
    for _ in 0..6 {
        assert!(bus.allow_skill_call("skill.burst").is_ok());
    }
    assert!(bus.allow_skill_call("skill.burst").is_err());

    // 3. TimelineEntry + replayable_entries
    bus.push_event("info", "ordinary log");
    bus.push_timeline_entry(
        "skill",
        "补齐词汇词性",
        "resource.align_pos_tags",
        "vocab:5",
        "Ctrl+Z 可撤销",
        true,
    );
    let replayable = bus.replayable_entries();
    assert_eq!(replayable.len(), 1);
    assert_eq!(replayable[0].action_id, "resource.align_pos_tags");
    assert!(!replayable[0].timestamp.is_empty());

    // 4. 7-group ExperienceMetrics + interception_rate + to_telemetry_json
    bus.metrics.inc_intent_resolved();
    bus.metrics.inc_intent_resolved();
    bus.metrics.inc_intent_fell_through();
    assert!((bus.metrics.interception_rate().unwrap() - (2.0 / 3.0)).abs() < 1e-6);
    bus.metrics.inc_suggestion("lesson.fill_empty", "accepted");
    bus.metrics.inc_suggestion("lesson.fill_empty", "applied");
    bus.metrics.inc_ambient("shown");
    bus.metrics.inc_guard_block();
    bus.metrics.inc_soft_run();
    bus.metrics.inc_auto_apply();
    let telem = bus.metrics.to_telemetry_json();
    assert_eq!(telem["intent"]["resolved"], 2);
    assert_eq!(telem["ambient"]["shown"], 1);
    assert_eq!(telem["guard"]["blocks"], 1);
    assert_eq!(telem["soft"]["runs"], 1);
    assert_eq!(telem["auto"]["applies"], 1);

    // 5. JobTray target_node + avg_duration_ms + eta_hint
    bus.record_job_duration_ms("AI Fill", 20_000);
    bus.register_job_full("j1", "AI Fill", Some("l1".into()), true);
    assert_eq!(bus.active_jobs_count(), 1);
    assert_eq!(bus.jobs[0].target_node.as_deref(), Some("l1"));
    assert_eq!(bus.jobs[0].avg_duration_ms, Some(20_000));
    bus.update_job_progress("j1", 0.5, "50%");
    assert_eq!(bus.jobs[0].eta_hint().as_deref(), Some("约 10 秒"));
    assert!(bus.request_cancel_job("j1"));
    assert!(bus.is_cancel_requested("j1"));
    bus.finish_job("j1", "done");
    assert_eq!(bus.active_jobs_count(), 0);
    assert_eq!(bus.jobs[0].eta_hint(), None);
    bus.clear_finished_jobs();
    assert!(bus.jobs.is_empty());

    // 6. PrecogCache fingerprint hit/miss/stale/budget skip
    let tmp = tempfile::tempdir().unwrap();
    let bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    assert!(bus.precog.is_stale());
    assert_eq!(
        bus.precog.refresh_from_bundle(&bundle, false),
        PrecogRefreshOutcome::SkippedBudget
    );
    assert_eq!(
        bus.precog.refresh_from_bundle(&bundle, true),
        PrecogRefreshOutcome::Miss
    );
    assert_eq!(
        bus.precog.refresh_from_bundle(&bundle, true),
        PrecogRefreshOutcome::Hit
    );
    bus.precog.mark_stale();
    assert!(bus.precog.is_stale());
    assert_eq!(
        bus.precog.refresh_from_bundle(&bundle, true),
        PrecogRefreshOutcome::Miss
    );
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
fn ocr_skill_lang_mapping_pdf_and_screenshot_encoder_validate_inputs() {
    assert_eq!(map_course_lang_to_tesseract("tr"), "tur+chi_sim+eng");
    assert_eq!(map_course_lang_to_tesseract("fr"), "fra+chi_sim+eng");
    assert_eq!(map_course_lang_to_tesseract("ja"), "jpn+chi_sim+eng");
    assert_eq!(map_course_lang_to_tesseract("tur+eng"), "tur+eng");

    let res = run_ocr_skill(std::path::Path::new("non_existent_image_12345.png"), "eng");
    assert!(!res.ok);
    assert!(res.error.is_some());

    let pdf_missing = run_ocr_on_pdf_or_image(std::path::Path::new("missing_doc_999.pdf"), "tr");
    assert!(!pdf_missing.ok);

    let tmp = tempfile::tempdir().unwrap();
    let bad_ext = tmp.path().join("notes.xyz");
    std::fs::write(&bad_ext, b"hello").unwrap();
    let res_bad = run_ocr_on_pdf_or_image(&bad_ext, "fr");
    assert!(!res_bad.ok);

    assert!(encode_rgba_to_png_data_url(0, 0, &[]).is_err());
    assert!(encode_rgba_to_png_data_url(4, 4, &[0u8; 3]).is_err());
}

#[test]
fn voice_skill_invokes_configured_whisper_cli_and_honors_lang() {
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(target_os = "windows")]
    let stub_path = {
        let p = tmp.path().join("mock_whisper.cmd");
        std::fs::write(&p, "@echo off\r\necho mock-transcript %*\r\n").unwrap();
        p
    };
    #[cfg(not(target_os = "windows"))]
    let stub_path = {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp.path().join("mock_whisper.sh");
        std::fs::write(&p, "#!/bin/sh\necho \"mock-transcript $*\"\n").unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    };

    let res = run_voice_skill(Some(stub_path.to_str().unwrap()), "tr-TR");
    assert_eq!(res.status, VoiceStatus::Ready);
    assert!(res.transcript.contains("mock-transcript"));
    assert!(res.transcript.contains("-l tr"));

    let wav = tmp.path().join("sample.wav");
    std::fs::write(&wav, b"RIFF").unwrap();
    let file_res = run_voice_file_skill(stub_path.to_str().unwrap(), &wav, "fr-FR");
    assert_eq!(file_res.status, VoiceStatus::Ready);
    assert!(file_res.transcript.contains("-l fr"));
}

#[test]
fn pos_skill_detects_missing_invalid_and_tag_conflict_plus_llm_patch_parser() {
    let mut bundle = turna_course_core::CourseBundle::default();
    let make = |id: &str, term: &str, tr: &str, pos: Option<&str>, tags: Vec<&str>| {
        let mut v = VocabEntry {
            id: id.to_string(),
            term: term.to_string(),
            translation: tr.to_string(),
            tags: tags.into_iter().map(ToString::to_string).collect(),
            ..Default::default()
        };
        if let Some(p) = pos {
            v.extra.insert("pos".to_string(), json!(p));
        }
        v
    };
    bundle.vocab.push(make("w1", "gelmek", "来", None, vec![]));
    bundle.vocab.push(make("w2", "ve", "和", None, vec![]));
    bundle.vocab.push(make("w3", "ben", "我", None, vec![]));
    bundle
        .vocab
        .push(make("w4", "merhaba", "你好", None, vec![]));
    bundle.vocab.push(make("w5", "iki", "二", None, vec![]));
    bundle
        .vocab
        .push(make("w6", "bu", "这个", Some("particle"), vec![]));
    bundle
        .vocab
        .push(make("w7", "gitmek", "去", Some("noun"), vec!["verb"]));

    let sugs = run_pos_skill(&bundle);
    for s in &sugs {
        assert!(
            turna_course_core::POS_TAGS.contains(&s.suggested_pos.as_str()),
            "POS suggestion `{}` is outside canonical 10-tag POS_TAGS",
            s.suggested_pos
        );
    }
    let find = |id: &str| sugs.iter().find(|s| s.word_id == id).unwrap();
    assert_eq!(find("w1").suggested_pos, "verb");
    assert_eq!(find("w1").issue_kind, PosIssueKind::Missing);
    assert_eq!(find("w2").suggested_pos, "conjunction");
    assert_eq!(find("w3").suggested_pos, "pronoun");
    assert_eq!(find("w4").suggested_pos, "interjection");
    assert_eq!(find("w5").suggested_pos, "numeral");
    assert_eq!(find("w6").suggested_pos, "determiner");
    assert_eq!(find("w6").issue_kind, PosIssueKind::Invalid);
    assert_eq!(find("w7").issue_kind, PosIssueKind::TagConflict);
    assert_eq!(find("w7").conflicting_tags, vec!["verb"]);

    // LLM reply parser validates closed set and emits reversible FieldPatch batch
    let llm_reply = json!({
        "entries": [
            {"id": "w1", "pos": "verb"},
            {"id": "w6", "pos": "determiner"},
            {"id": "w7", "pos": "bogus_pos"},
            {"id": "unknown-id", "pos": "noun"}
        ]
    });
    let patches = parse_pos_align_llm_reply(&llm_reply, &bundle);
    assert_eq!(patches.len(), 2);
    for p in &patches {
        p.apply(&mut bundle).unwrap();
    }
    assert_eq!(bundle.vocab[0].extra.get("pos"), Some(&json!("verb")));
    assert_eq!(bundle.vocab[5].extra.get("pos"), Some(&json!("determiner")));
}

#[test]
fn resource_stubs_strip_tags_batch_polish_batch_template_and_convert_to_listening() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    // Seed stubs across ALL 3 resource tables
    store.bundle.vocab[0].translation = "[待补]".to_string();
    store.bundle.vocab[0].tags = vec!["greeting".to_string(), "needs-review".to_string()];
    store.bundle.expressions.push(ExpressionEntry {
        id: "e-stub".to_string(),
        term: "Hoş geldiniz".to_string(),
        translation: String::new(),
        tags: vec!["auto-fix".to_string()],
        ..Default::default()
    });
    store.bundle.grammar_points.push(GrammarPoint {
        id: "g-stub".to_string(),
        title: "元音和谐".to_string(),
        explanation: "[待补]".to_string(),
        ..Default::default()
    });

    let stubs = select_resource_stubs(&store.bundle);
    assert!(stubs
        .iter()
        .any(|s| s.kind == "vocab" && s.id == store.bundle.vocab[0].id));
    assert!(stubs
        .iter()
        .any(|s| s.kind == "expression" && s.id == "e-stub"));
    assert!(stubs
        .iter()
        .any(|s| s.kind == "grammar" && s.id == "g-stub"));

    let vid = store.bundle.vocab[0].id.clone();
    let reply = json!({
        "entries": [
            {"id": vid, "field": "translation", "value": "你好"},
            {"id": "e-stub", "field": "translation", "value": "欢迎光临"},
            {"id": "g-stub", "field": "explanation", "value": "前后元音和谐规则"},
            {"id": vid, "field": "id", "value": "hacked"}
        ]
    });
    let patches = build_stub_fill_patches(
        &store.bundle,
        &reply,
        &[vid.clone(), "e-stub".to_string(), "g-stub".to_string()],
    );
    for p in &patches {
        p.apply(&mut store.bundle).unwrap();
    }
    assert_eq!(store.bundle.vocab[0].translation, "你好");
    assert_eq!(
        store.bundle.vocab[0].tags,
        vec!["greeting"],
        "needs-review tag must be stripped while preserving normal tags"
    );
    let e_stub = store
        .bundle
        .expressions
        .iter()
        .find(|e| e.id == "e-stub")
        .unwrap();
    assert_eq!(e_stub.translation, "欢迎光临");
    assert!(e_stub.tags.is_empty());
    let g_stub = store
        .bundle
        .grammar_points
        .iter()
        .find(|g| g.id == "g-stub")
        .unwrap();
    assert_eq!(g_stub.explanation, "前后元音和谐规则");

    // Batch polish parser respects field whitelist
    let polish_reply = json!({
        "entries": [
            {"id": vid, "field": "pronunciation", "value": "mer-ha-ba"},
            {"id": vid, "field": "term", "value": "SHOULD-BE-DROPPED"}
        ]
    });
    let polish_patches = parse_batch_polish_patches(
        &store.bundle,
        "vocab",
        &polish_reply,
        std::slice::from_ref(&vid),
    );
    assert_eq!(polish_patches.len(), 1);
    polish_patches[0].apply(&mut store.bundle).unwrap();
    assert_eq!(
        store.bundle.vocab[0].pronunciation.as_deref(),
        Some("mer-ha-ba")
    );

    // Deterministic batch_set_lesson_template with SINGLE Undo (use section2 which has 2 lessons)
    let s1 = store.bundle.sections[1].id.clone();
    let u1 = store.bundle.sections[1].units[0].id.clone();
    let l0 = store.bundle.sections[1].units[0].lessons[0].id.clone();
    let l1 = store.bundle.sections[1].units[0].lessons[1].id.clone();
    let orig_t0 = store.bundle.sections[1].units[0].lessons[0]
        .template
        .clone();
    let orig_t1 = store.bundle.sections[1].units[0].lessons[1]
        .template
        .clone();

    let switched = batch_set_lesson_template(
        &mut store,
        &[
            (s1.clone(), u1.clone(), l0.clone()),
            (s1.clone(), u1.clone(), l1.clone()),
        ],
        TemplateType::Mastery,
    )
    .unwrap();
    assert_eq!(switched, 2);
    assert_eq!(
        store.bundle.sections[1].units[0].lessons[0]
            .template
            .as_deref(),
        Some("mastery")
    );
    assert_eq!(
        store.bundle.sections[1].units[0].lessons[1]
            .template
            .as_deref(),
        Some("mastery")
    );
    assert!(store.undo(), "single undo must revert entire batch");
    assert_eq!(
        store.bundle.sections[1].units[0].lessons[0].template,
        orig_t0
    );
    assert_eq!(
        store.bundle.sections[1].units[0].lessons[1].template,
        orig_t1
    );

    // Deterministic convert_item_to_listening (zero-LLM) on section1's intro lesson (2 items)
    let s0 = store.bundle.sections[0].id.clone();
    let u0 = store.bundle.sections[0].units[0].id.clone();
    let l0_intro = store.bundle.sections[0].units[0].lessons[0].id.clone();
    let before_id = store.bundle.sections[0].units[0].lessons[0].content["subLessons"][0]["stages"]
        [0]["items"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let patch = convert_item_to_listening(&mut store, &s0, &u0, &l0_intro, 1).unwrap();
    let converted = &store.bundle.sections[0].units[0].lessons[0].content["subLessons"][0]
        ["stages"][0]["items"][1];
    assert_eq!(converted["runtimeType"].as_str(), Some("listenAndPick"));
    assert_eq!(converted["id"].as_str(), Some(before_id.as_str()));
    assert!(matches!(patch, CoursePatch::ItemPatch { .. }));
    assert!(store.undo());
}

#[test]
fn compare_sections_with_jaccard_only_samples_cefr_empty_and_structured_why() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    // Make a lesson empty in section 2 and add a warning problem
    store.bundle.sections[1].level = Some("A2".to_string());
    store.bundle.sections[1].units[0].lessons[0].content.clear();

    let detailed = compare_sections_detailed(&store, "1 2").unwrap();
    assert_eq!(detailed.b.level, "A2");
    assert_eq!(detailed.b.empty_lesson_count, 1);
    assert!((0.0..=1.0).contains(&detailed.jaccard_overlap));

    let cmp = compare_sections_summary_args(&store, "1 2");
    assert!(cmp.contains("章节对比"));
    assert!(cmp.contains("Jaccard"));
    assert!(cmp.contains("CEFR"));
    assert!(cmp.contains("空 1"));
    assert!(build_help_summary().contains("/why"));

    // Structured /why includes warnings AND 6 content_quality dimensions
    assert!(explain_validation_why(&store).contains("无校验"));
    let clean_why = explain_validation_why_structured(&store);
    assert!(
        clean_why
            .items
            .iter()
            .any(|i| i.rule_id == "quality_coverage"
                && i.action_id.as_deref() == Some("lesson.fill_empty")),
        "expected quality_coverage item for empty lesson, got {:?}",
        clean_why.items
    );

    store.last_problems.push(Problem {
        level: ProblemLevel::Warning,
        path: "vocab.json".to_string(),
        message: "unknown pos `particle` on word w-1".to_string(),
    });
    let warn_why = explain_validation_why_structured(&store);
    assert!(warn_why.items.iter().any(|i| i.message.contains("[警告]")
        && i.action_id.as_deref() == Some("resource.align_pos_tags")));

    assert!(build_save_brief(&store, 2).contains("SaveBrief"));
    assert!(build_save_brief(&store, 2).contains("课"));
    assert!(build_publish_brief(&store).contains("PublishBrief"));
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
fn suggestions_dispatch_real_skills_across_p1_p2_p3_and_surface_awareness() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    // Seed P1 empty lesson, P2 listening gap, P2 grammar placeholder stub, P3 reading empty
    store.bundle.sections[0].units[0].lessons[0].content.clear();
    let mut listening = build_preset_lesson("listening-3phase", Some("听力缺口课")).unwrap();
    listening.content["listeningPhases"][1]["transcript"] = json!("");
    store.bundle.sections[0].units[0].lessons.push(listening);

    let mut reading = build_preset_lesson("reading-3q", Some("空阅读课")).unwrap();
    reading.content["readingPassage"]["paragraphs"] = json!([]);
    reading.content["readingPassage"]["linkedWordIds"] = json!([]);
    store.bundle.sections[0].units[0].lessons.push(reading);

    store.bundle.grammar_points.push(GrammarPoint {
        id: "g-need".to_string(),
        title: "待补语法".to_string(),
        explanation: "[待补]".to_string(),
        ..Default::default()
    });

    let mut bus = ContextBus::default();
    bus.update_focus_full(
        "resources",
        "resources",
        Some(store.bundle.sections[0].id.clone()),
        None,
        None,
        vec![],
    );
    let policy = PolicyEngine::default();
    let ctx = SuggestionContext {
        workshop_unfinished_drafts: 1,
        workshop_attachments: 2,
        workshop_image_attachments: 2,
        selected_resource_count: 3,
        ai_configured: true,
    };
    let sugs = compute_proactive_suggestions_with_ctx(&store, &bus, &policy, &ctx);
    assert!(sugs.iter().any(|s| s.id == "p1-workshop-unfinished"));
    assert!(sugs.iter().any(|s| s.id == "p2-workshop-ocr"));
    // P1 empty lesson -> FillEmptyLessonAi when AI configured
    assert!(sugs.iter().any(|s| s.priority == Priority::P1
        && matches!(s.action, SuggestionAction::FillEmptyLessonAi { .. })));
    // P2 hygiene scans all 3 tables (including grammar `[待补]`) -> FillResourceStubs
    assert!(sugs
        .iter()
        .any(|s| s.id == "p2-hygiene" && s.action == SuggestionAction::FillResourceStubs));
    // P2 multi-resource on resources surface -> BatchPolishResources
    assert!(
        sugs.iter()
            .any(|s| s.id == "p2-multi-resource"
                && s.action == SuggestionAction::BatchPolishResources)
    );
    // P2 listening -> FillListeningGaps
    assert!(sugs.iter().any(|s| s.id == "p2-listening"
        && matches!(s.action, SuggestionAction::FillListeningGaps { .. })));
    // P3 reading_empty -> GenerateReadingPassage, spiral_gap -> SpiralVocabUnit
    assert!(sugs.iter().any(|s| s.priority == Priority::P3
        && matches!(s.action, SuggestionAction::GenerateReadingPassage { .. })));
    assert!(sugs.iter().any(|s| s.priority == Priority::P3
        && matches!(s.action, SuggestionAction::SpiralVocabUnit { .. })));
    // P3 contextual focus edit -> EditFocusedNode
    assert!(sugs.iter().any(|s| s.id == "p3-context-edit"
        && matches!(s.action, SuggestionAction::EditFocusedNode { .. })));

    // Surface-awareness: switching to "editor" suppresses `p2-multi-resource`
    bus.update_focus_full(
        "editor",
        "editor",
        Some(store.bundle.sections[0].id.clone()),
        None,
        None,
        vec![],
    );
    let editor_sugs = compute_proactive_suggestions_with_ctx(&store, &bus, &policy, &ctx);
    assert!(!editor_sugs.iter().any(|s| s.id == "p2-multi-resource"));

    // When AI is NOT configured, P1 empty_lesson falls back to ApplyPreset
    let no_ai_ctx = SuggestionContext {
        ai_configured: false,
        ..ctx.clone()
    };
    let no_ai_sugs = compute_proactive_suggestions_with_ctx(&store, &bus, &policy, &no_ai_ctx);
    assert!(no_ai_sugs
        .iter()
        .any(|s| s.priority == Priority::P1
            && matches!(s.action, SuggestionAction::ApplyPreset { .. })));

    let active = active_suggestion_id_set(&store, &policy, &ctx);
    assert!(active.contains("p1-workshop-unfinished"));
}

#[test]
fn save_pipeline_and_goal_plan_with_prefer_ai_subset_merge_and_no_fake_listening() {
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();

    store.bundle.vocab[0].extra.remove("pos");
    store.bundle.vocab[0].translation = "[待补]".to_string();
    store.bundle.vocab[0].tags.push("needs-review".to_string());
    if store.bundle.sections.len() > 1 {
        store.bundle.sections[1].units[0].lessons[0].content.clear();
    } else {
        store.bundle.sections[0].units[0].lessons[0].content.clear();
    }
    let mut listening = build_preset_lesson("listening-3phase", Some("缺台词听力")).unwrap();
    let listen_lid = listening.id.clone();
    listening.content["listeningPhases"][0]["transcript"] = json!("");
    listening.content["listeningPhases"][0]["audioAsset"] = json!("");
    store.bundle.sections[0].units[0].lessons.push(listening);

    // 1. `build_goal_plan_with_mode("", &store, true)` schedules AI fill even with empty goal text
    let ai_plan = build_goal_plan_with_mode("", &store, true);
    assert!(ai_plan
        .steps
        .iter()
        .any(|s| matches!(s.kind, GoalStepKind::FillEmptyLessonWithAi { .. })));

    // 2. Listening step NEVER writes fake placeholder audioAsset/transcript in offline sandbox
    let listen_plan = build_goal_plan("补齐听力音频", &store);
    let listen_preview = run_goal_in_sandbox(&store, &listen_plan);
    let cand_listen = listen_preview.candidate_bundle.sections[0].units[0]
        .lessons
        .iter()
        .find(|l| l.id == listen_lid)
        .unwrap();
    assert_eq!(
        cand_listen.content["listeningPhases"][0]["transcript"].as_str(),
        Some("")
    );
    assert_eq!(
        cand_listen.content["listeningPhases"][0]["audioAsset"].as_str(),
        Some("")
    );

    // 3. Post-preview subset merge applies ONLY selected step IDs with single Undo
    let mut full_plan = build_goal_plan("", &store);
    for s in &mut full_plan.steps {
        if matches!(
            s.kind,
            GoalStepKind::NormalizeVocabPos | GoalStepKind::FillEmptyLessonWithPreset { .. }
        ) {
            s.selected = true;
        }
    }
    let preview = run_goal_in_sandbox(&store, &full_plan);
    assert!(!preview.selected_steps.is_empty());
    let applied_cnt = apply_goal_subset(&mut store, &preview, &["goal-pos".to_string()]).unwrap();
    assert_eq!(applied_cnt, 1);
    assert!(
        store.bundle.vocab[0].extra.contains_key("pos"),
        "selected POS step must be applied"
    );
    assert!(
        store.bundle.sections[1].units[0].lessons[0].is_empty(),
        "unselected empty-lesson fill step must remain untouched"
    );
    assert!(store.undo());
    assert!(!store.bundle.vocab[0].extra.contains_key("pos"));

    // 4. LLM goal expand parser & synthesizer
    assert!(
        parse_goal_expand_reply(&json!({"actions":["lesson.fill_empty"],"confidence":0.2}))
            .is_none()
    );
    let expanded_actions = parse_goal_expand_reply(&json!({
        "actions": ["lesson.fill_empty", "listening.fill_gaps", "unknown.evil"],
        "confidence": 0.85
    }))
    .unwrap();
    assert_eq!(
        expanded_actions,
        vec!["lesson.fill_empty", "listening.fill_gaps"]
    );
    let expanded_plan =
        build_goal_plan_from_focus_actions("完善空课和听力", &store, &expanded_actions);
    assert!(!expanded_plan.steps.is_empty());

    // 5. Post-save yellow hint covers empty lessons, placeholders, and needs-review tags
    let hint = build_post_save_hint(&store);
    assert!(hint.has_hints);
    assert!(hint.empty_lesson_count >= 1);
    assert!(hint.placeholder_count >= 1);
    assert!(hint.needs_review_count >= 1);

    // Save pipeline on a schema-valid store with `[待补]` + `needs-review` populates BOTH
    // `save_brief` (including lesson_count & placeholder_count) and yellow `quality_hint`
    let tmp_save = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp_save.path(), &NewCourseConfig::default()).unwrap();
    let mut save_store = CourseStore::new();
    save_store.load(tmp_save.path()).unwrap();
    save_store.bundle.vocab[0].translation = "[待补]".to_string();
    save_store.bundle.vocab[0]
        .tags
        .push("needs-review".to_string());
    let save = run_save_pipeline(&mut save_store, &NativeCourseValidator, true, true);
    assert!(save.ok);
    assert!(save.save_brief.is_some());
    assert!(save.quality_hint.is_some());
    let brief = save.save_brief.as_deref().unwrap();
    assert!(brief.contains("课") && brief.contains("待补"));
    let qhint = save.quality_hint.as_deref().unwrap();
    assert!(qhint.contains("待补") && qhint.contains("needs-review") && qhint.contains("警告"));
}

#[test]
fn all_canonical_slash_commands_and_llm_intent_parser_route_cleanly() {
    assert!(SLASH_COMMANDS.len() >= 70);
    let store = CourseStore::new();
    for (cmd, _desc) in SLASH_COMMANDS {
        let base = cmd.split_whitespace().next().unwrap_or(cmd);
        let input = match base {
            "/mode" => "/mode active".to_string(),
            "/goal" => "/goal 补全词汇词性".to_string(),
            "/goal-expand" => "/goal-expand 提升全课质量".to_string(),
            "/batch-template" | "/lesson.batch_set_template" => format!("{base} practice"),
            "/edit" | "/unit.edit" | "/item.rewrite" | "/outline" | "/screenshot"
            | "/regenerate" | "/batch-regen" | "/unit-batch-regen" | "/grounded-fill" => {
                format!("{base} test")
            }
            _ => base.to_string(),
        };
        let parsed = route_user_intent(&input, &store);
        assert!(
            !matches!(parsed, RoutedIntent::Unknown(_)),
            "slash command `{input}` (from `{cmd}`) fell back to Unknown"
        );
    }

    // Verify all 8 health action_ids route cleanly
    assert_eq!(
        route_user_intent("/reading.passages_gen", &store),
        RoutedIntent::GenerateReadingPassage
    );
    assert_eq!(
        route_user_intent("/lesson.fill_empty", &store),
        RoutedIntent::FillEmptyLesson
    );
    assert_eq!(
        route_user_intent("/unit.spiral_vocab", &store),
        RoutedIntent::SpiralVocabUnit
    );
    assert_eq!(
        route_user_intent("/quality.campaign_worst_n", &store),
        RoutedIntent::OpenQualityCampaign
    );
    assert_eq!(
        route_user_intent("/listening.fill_gaps", &store),
        RoutedIntent::FillListeningGaps
    );
    assert_eq!(
        route_user_intent("/listening.transcript_gap", &store),
        RoutedIntent::FillListeningTranscriptGap
    );
    assert_eq!(
        route_user_intent("/resource.dedupe_suggest", &store),
        RoutedIntent::DedupeResources
    );
    assert_eq!(
        route_user_intent("/resource.resolve_term_conflicts", &store),
        RoutedIntent::RunTermConflictSkill
    );

    // Verify LLM intent parser closed-set + confidence gate
    assert!(parse_llm_intent_reply(
        &json!({"action_id": "lesson.balance", "confidence": 0.40}),
        "平衡一下题型",
        &store
    )
    .is_none());
    assert!(parse_llm_intent_reply(
        &json!({"action_id": "not.in.allowlist", "confidence": 0.99}),
        "hack",
        &store
    )
    .is_none());
    let ok = parse_llm_intent_reply(
        &json!({"action_id": "lesson.balance", "confidence": 0.88}),
        "帮我平衡一下这节课的题型",
        &store,
    )
    .unwrap();
    assert_eq!(ok.intent, RoutedIntent::BalanceLesson);
    assert!(ok.requires_confirm_s04);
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
fn outline_skill_valid_templates_numbered_comments_and_never_standard() {
    // 1. Legacy H1 Markdown outline continues to work
    let md_text = "# 第一单元 问候\n- 自我介绍\n- 礼貌用语\n# 第二单元 饮食\n- 点菜";
    let md_units = parse_outline_text(md_text);
    assert_eq!(md_units.len(), 2);
    assert_eq!(md_units[0].lessons.len(), 2);
    assert_eq!(md_units[1].lessons.len(), 1);

    // 2. Numbered outline + `#` comment lines + `[template]` tags
    let rich_outline = "\
# 这是注释行，应被忽略
#comment without space
1. 问候与寒暄
  1.1 你好与告别 [intro]
  1.2 机场对话 [dialogue]
  1.3 听力训练 [listening]
2. 日常阅读 [reading]
  2.1 咖啡馆短文
  2.2 语法导览 [guide]
  2.3 巩固练习 [practice]
  2.4 单元复习 [review]
  2.5 综合测验 [mastery]";

    let units = parse_outline_text(rich_outline);
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].name, "问候与寒暄");
    assert_eq!(
        units[0].lesson_templates,
        vec!["intro", "dialogue", "listening"]
    );
    assert_eq!(units[1].name, "日常阅读");
    assert_eq!(
        units[1].lesson_templates,
        vec!["reading", "guide", "practice", "review", "mastery"]
    );

    // 3. Apply onto a real section -> NEVER produces `template == "standard"`, initializes valid content
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    let sec_id = store.bundle.sections[0].id.clone();

    let (u_cnt, l_cnt) = apply_outline_to_section(&mut store, &sec_id, rich_outline).unwrap();
    assert_eq!((u_cnt, l_cnt), (2, 8));
    for u in &store.bundle.sections[0].units {
        for l in &u.lessons {
            assert_ne!(
                l.template.as_deref(),
                Some("standard"),
                "outline MUST NEVER assign invalid `standard` template"
            );
            assert!(
                !l.content.is_empty(),
                "outline lesson `{}` must initialize TemplateType::default_content()",
                l.name
            );
        }
    }
}

#[test]
fn author_memory_persists_and_clears_profile_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("author_profile.json");
    let mut am = AuthorMemory::default();
    am.preferred_templates.insert("dialogue".to_string(), 3);
    am.slash_frequency.insert("/validate".to_string(), 5);
    am.add_style_hint("口语化教学");
    am.set_language_pref("tr", "standard");
    am.save(&p).unwrap();

    let mut loaded = AuthorMemory::load(&p);
    assert_eq!(loaded.preferred_templates.get("dialogue"), Some(&3));
    assert_eq!(loaded.style_hints, vec!["口语化教学"]);
    assert_eq!(
        loaded.language_prefs.get("tr").map(String::as_str),
        Some("standard")
    );
    loaded.clear_file(Some(&p)).unwrap();
    let cleared = AuthorMemory::load(&p);
    assert!(cleared.preferred_templates.is_empty());
    assert!(cleared.style_hints.is_empty());
    assert!(cleared.language_prefs.is_empty());
}

#[test]
fn soft_autopilot_quote_stripping_preserves_interior_quotes_and_normalizes_cleanly() {
    // CRITICAL quote-stripping guard: interior quotes of the same kind MUST NOT be corrupted
    assert_eq!(strip_wrapping_quotes("\"a\"b\""), None);
    assert_eq!(strip_wrapping_quotes("“a”“b”"), None);
    assert_eq!(strip_wrapping_quotes("「甲」「乙」"), None);
    assert_eq!(
        strip_wrapping_quotes("\"merhaba\""),
        Some("merhaba".to_string())
    );
    assert_eq!(
        strip_wrapping_quotes("「Merhaba」"),
        Some("Merhaba".to_string())
    );

    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let mut store = CourseStore::new();
    store.load(tmp.path()).unwrap();
    store.bundle.vocab[0].term = "  “merhaba”  ".to_string();
    store.bundle.vocab[0].pronunciation = Some("  mer\u{00A0}ha  ba  ".to_string());
    store.bundle.vocab[1].term = "\"a\"b\"".to_string();

    let preview = preview_soft_autopilot(&store.bundle);
    assert!(preview.total_changes() >= 1);
    let applied = run_soft_autopilot(&mut store);
    assert!(applied.total_changes() >= 1);
    assert_eq!(store.bundle.vocab[0].term, "merhaba");
    assert_eq!(
        store.bundle.vocab[1].term, "\"a\"b\"",
        "interior quote string must remain uncorrupted"
    );
}

#[test]
fn async_parity_skill_signatures_compile() {
    // Compile-time verification that all newly added async AI skills & LLM routers type-check cleanly.
    let _ = (
        run_pos_align_llm,
        ai_generate_commit_message,
        ai_explain_git_diff,
        ai_fill_resource_stubs_batch,
        ai_batch_polish_resources,
        ai_fill_listening_gaps_skill,
        ai_fill_listening_transcript_gap_skill,
        ai_regenerate_lesson_skill,
        ai_regenerate_unit_skill,
        ai_batch_regenerate_lessons_skill,
        ai_batch_regenerate_units_skill,
        ai_balance_lesson_skill,
        ai_spiral_vocab_unit_skill,
        ai_generate_reading_passage_skill,
        ai_generate_similar_item,
        ai_boost_distractors,
        classify_intent_llm,
        expand_goal_with_llm,
    );
}

#[test]
fn batch5_goal_depends_on_budget_guard_aliases_suggestions_and_cancellation() {
    // 1. `goal.merge` in SET_C_DANGEROUS_CONFIRM & daily budget circuit breaker
    assert!(SET_C_DANGEROUS_CONFIRM.contains(&"goal.merge"));
    let mut engine = PolicyEngine::new(PolicyConfig {
        mode: ExperienceMode::Copilot,
        daily_ai_budget_usd: 1.50,
        ..Default::default()
    });
    assert!(matches!(
        engine.evaluate("intent.llm", true, false, 1.50),
        PolicyDecision::Deny(_)
    ));

    // 2. New slash command aliases route consistently
    let mut store = CourseStore::new();
    let tmp = tempfile::tempdir().unwrap();
    let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    store.load(tmp.path()).unwrap();

    for (cmd, expected) in [
        ("/fill", RoutedIntent::FillEmptyLesson),
        ("/soft", RoutedIntent::PreviewSoftAutopilot),
        ("/pos-align", RoutedIntent::RunPosSkill),
        ("/attachments", RoutedIntent::OpenWorkshop),
        ("/publish", RoutedIntent::ShowPublishBrief),
        ("/commit-message", RoutedIntent::GenerateGitCommitMessage),
    ] {
        let meta = route_user_intent_meta(cmd, &store);
        assert_eq!(meta.intent, expected, "alias {cmd} failed to route");
        assert_eq!(meta.confidence, 1.0);
    }

    // 3. Proactive suggestions: `p2-attachments` & `p3-lesson-balance`
    // Make first non-empty lesson monotonic with 4 multipleChoice items
    if let Some(sec) = store.bundle.sections.first_mut() {
        if let Some(unit) = sec.units.first_mut() {
            if let Some(lesson) = unit.lessons.first_mut() {
                lesson.content.clear();
                lesson.content.insert(
                    "stages".to_string(),
                    serde_json::json!([{
                        "id": "st1",
                        "name": "Practice",
                        "items": [
                            {"id": "q1", "runtimeType": "multipleChoice", "prompt": "1", "options": ["a", "b"], "correctIndex": 0},
                            {"id": "q2", "runtimeType": "multipleChoice", "prompt": "2", "options": ["a", "b"], "correctIndex": 0},
                            {"id": "q3", "runtimeType": "multipleChoice", "prompt": "3", "options": ["a", "b"], "correctIndex": 0},
                            {"id": "q4", "runtimeType": "multipleChoice", "prompt": "4", "options": ["a", "b"], "correctIndex": 0}
                        ]
                    }]),
                );
            }
        }
    }
    let bus = ContextBus::default();
    let ctx = SuggestionContext {
        workshop_attachments: 2,
        ..Default::default()
    };
    let sugs = compute_proactive_suggestions_with_ctx(&store, &bus, &engine, &ctx);
    assert!(sugs.iter().any(|s| s.id == "p2-attachments"));
    assert!(sugs.iter().any(|s| s.id == "p3-lesson-balance"
        && matches!(s.action, SuggestionAction::BalanceLesson { .. })));

    // 4. Goal `depends_on` validation inside `apply_goal_subset`
    let step_dep = GoalStepOutcome {
        step_id: "goal-autopilot".to_string(),
        title: "前置规范化".to_string(),
        badge: "Skill".to_string(),
        applied: true,
        depends_on: Vec::new(),
        patches: Vec::new(),
    };
    let step_child = GoalStepOutcome {
        step_id: "goal-pos".to_string(),
        title: "词性补齐".to_string(),
        badge: "Skill".to_string(),
        applied: true,
        depends_on: vec!["goal-autopilot".to_string()],
        patches: Vec::new(),
    };
    let preview = GoalSandboxPreview {
        candidate_bundle: store.bundle.clone(),
        base_fingerprint: compute_bundle_fingerprint(&store.bundle),
        diff: Default::default(),
        step_badges: Vec::new(),
        summary: "test".to_string(),
        selected_steps: vec![false, true],
        step_outcomes: vec![step_dep, step_child],
    };
    let err = apply_goal_subset(&mut store, &preview, &["goal-pos".to_string()]).unwrap_err();
    assert!(err.contains("前置规范化"));
    assert_eq!(
        apply_goal_subset(
            &mut store,
            &preview,
            &["goal-autopilot".to_string(), "goal-pos".to_string()]
        )
        .unwrap(),
        2
    );

    // 5. Telemetry JSON & PrecogCache refresh
    let mut precog = PrecogCache::default();
    assert_ne!(
        precog.refresh_from_bundle(&store.bundle, false),
        PrecogRefreshOutcome::Miss
    );
    assert_eq!(
        precog.refresh_from_bundle(&store.bundle, true),
        PrecogRefreshOutcome::Miss
    );
    let tel = bus.metrics.to_telemetry_json();
    assert!(tel.get("job").is_some());
    assert!(tel.get("intent").is_some());

    // 6. Cancellable batch regeneration aborts cleanly when AtomicBool is armed
    let flag = std::sync::atomic::AtomicBool::new(true);
    let ai_client = turna_ai::AiClient::new();
    let ai_cfg = turna_ai::AiConfig::default();
    let sec = store.bundle.sections[0].clone();
    let uid = sec.units[0].id.clone();
    let lid = sec.units[0].lessons[0].id.clone();
    let targets = [(uid, lid)];
    let fut = std::pin::pin!(ai_batch_regenerate_lessons_skill_cancellable(
        &ai_client,
        &ai_cfg,
        &sec,
        &targets,
        "",
        "tr",
        Some(&flag),
    ));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let std::task::Poll::Ready(res) = std::future::Future::poll(fut, &mut cx) else {
        panic!("expected immediate Ready(Err) when cancel flag is pre-armed");
    };
    assert!(res.unwrap_err().contains("取消"));
}
