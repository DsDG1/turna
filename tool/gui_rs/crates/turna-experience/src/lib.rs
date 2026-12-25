pub mod autopilot;
pub mod context_bus;
pub mod goal;
pub mod intent;
pub mod memory;
pub mod patch;
pub mod policy;
pub mod skills;
pub mod suggestions;

pub use autopilot::{
    build_post_save_hint, normalize_bundle_in_place, preview_soft_autopilot,
    preview_soft_autopilot_items, preview_soft_autopilot_items_limited, run_save_pipeline,
    run_save_pipeline_with_bus, run_soft_autopilot, strip_wrapping_quotes, AutopilotSummary,
    PostSaveHintSummary, SavePipelineResult, SoftFixPreview,
};
pub use context_bus::{
    BackgroundJobInfo, BundleAnalysisCache, CircuitState, ContextBus, ContextEvent, DeferEntry,
    ExperienceMetrics, FocusSnapshot, PrecogCache, PrecogRefreshOutcome, ResolvedFocus,
    TimelineEntry,
};
pub use goal::{
    apply_goal_subset, build_goal_plan, build_goal_plan_from_focus_actions,
    build_goal_plan_with_mode, expand_goal_with_llm, parse_goal_expand_reply, run_goal_in_sandbox,
    run_goal_in_sandbox_async, GoalPlan, GoalSandboxPreview, GoalStep, GoalStepKind,
    GoalStepOutcome, GOAL_EXPAND_ALLOWED_ACTIONS, GOAL_LLM_MIN_CONFIDENCE, MAX_GOAL_STEPS,
};
pub use intent::{
    build_help_summary, classify_intent_llm, compare_sections_detailed, compare_sections_summary,
    compare_sections_summary_args, explain_validation_why, explain_validation_why_structured,
    parse_llm_intent_reply, route_action_id, route_user_intent, route_user_intent_meta, IntentMeta,
    RoutedIntent, SectionCompareReport, SectionCompareSnapshot, WhyExplanation, WhyItem,
    ALLOWED_LLM_ACTION_IDS, LLM_INTENT_MIN_CONFIDENCE, SLASH_COMMANDS,
};
pub use memory::{redact_memory_text, AuthorMemory, MemoryStore, ProjectMemory, SessionMemory};
pub use patch::{
    compute_bundle_fingerprint, compute_node_fingerprint, field_diff_lines,
    lesson_patches_from_section_diff, ConflictGuard, CoursePatch, TransactionSnapshot,
};
pub use policy::{
    AuditEntry, AutoApplyToken, EffectiveExperienceFlags, ExperienceFeatureFlags, ExperienceMode,
    PolicyConfig, PolicyDecision, PolicyEngine, SET_B_HARD_DENY, SET_C_DANGEROUS_CONFIRM,
    SILENT_DRIVE_ALLOWLIST,
};
pub use skills::{
    ai_balance_lesson_skill, ai_batch_polish_resources, ai_batch_regenerate_lessons_skill,
    ai_batch_regenerate_lessons_skill_cancellable, ai_batch_regenerate_units_skill,
    ai_batch_regenerate_units_skill_cancellable, ai_boost_distractors, ai_explain_git_diff,
    ai_fill_listening_gaps_skill, ai_fill_listening_transcript_gap_skill,
    ai_fill_resource_stubs_batch, ai_generate_commit_message, ai_generate_reading_passage_skill,
    ai_generate_similar_item, ai_regenerate_lesson_skill, ai_regenerate_unit_skill,
    ai_spiral_vocab_unit_skill, apply_outline_to_section, batch_set_lesson_template,
    build_publish_brief, build_save_brief, build_stub_fill_patches, clamp_transcript,
    convert_item_to_listening, encode_rgba_to_png_data_url, gather_git_diff,
    is_tesseract_available, map_course_lang_to_tesseract, parse_batch_polish_patches,
    parse_outline_text, parse_pos_align_llm_reply, run_git_skill_summary, run_ocr_on_pdf_or_image,
    run_ocr_skill, run_pos_align_llm, run_pos_skill, run_screenshot_skill, run_term_conflict_skill,
    run_voice_file_skill, run_voice_skill, select_resource_stubs, suggest_commit_message,
    OcrResult, OutlineDraftUnit, PosIssueKind, PosSuggestion, ResourceStubEntry,
    TermConflictProposal, VoiceCaptureResult, VoiceStatus, TRANSCRIPT_MAX_CHARS,
};
pub use suggestions::{
    active_suggestion_id_set, compute_proactive_suggestions,
    compute_proactive_suggestions_with_ctx, compute_suggestions_and_active_ids, Priority,
    Suggestion, SuggestionAction, SuggestionContext,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use turna_course_core::{init_new_course, CourseStore, NativeCourseValidator, NewCourseConfig};

    #[test]
    fn soft_autopilot_trims_cjk_quotes_dedups_and_previews() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        store.bundle.vocab[0].term = "  「\u{200B}Merhaba\u{3000}  dünya」  ".to_string();
        store.bundle.vocab[0].pronunciation = Some("  “mer-ha-ba” ".to_string());
        store.bundle.sections[0].units[0].lessons[0].prerequisite_lesson_ids =
            vec!["l-a".to_string(), "l-a".to_string()];

        let (prev_sum, prev_items) = preview_soft_autopilot_items(&store.bundle);
        assert!(prev_sum.total_changes() >= 3);
        assert!(prev_items.iter().any(|p| p.location.ends_with(".term")));
        assert!(prev_items
            .iter()
            .any(|p| p.location.ends_with(".pronunciation")));

        let summary = run_soft_autopilot(&mut store);
        assert_eq!(store.bundle.vocab[0].term, "Merhaba dünya");
        assert_eq!(
            store.bundle.vocab[0].pronunciation.as_deref(),
            Some("mer-ha-ba")
        );
        assert_eq!(
            store.bundle.sections[0].units[0].lessons[0]
                .prerequisite_lesson_ids
                .len(),
            1
        );
        assert!(summary.deduped_refs >= 1);
        assert!(store.undo());
        assert_eq!(
            store.bundle.vocab[0].term,
            "  「\u{200B}Merhaba\u{3000}  dünya」  "
        );
    }

    #[test]
    fn policy_engine_four_modes_budget_sets_and_emergency_demote() {
        let mut engine = PolicyEngine::new(PolicyConfig {
            mode: ExperienceMode::Immersive,
            daily_ai_budget_usd: 1.0,
            flags: ExperienceFeatureFlags::default(),
        });
        assert_eq!(ExperienceMode::Observer.presence_level(), 0);
        assert_eq!(ExperienceMode::Immersive.presence_level(), 3);

        // Set B hard deny
        assert!(matches!(
            engine.evaluate("git.force_push", false, true, 0.0),
            PolicyDecision::Deny(_)
        ));
        // Set C dangerous always requires confirmation even in Immersive
        assert!(matches!(
            engine.evaluate("goal.merge", false, true, 0.0),
            PolicyDecision::ConfirmRequired(_)
        ));
        // Voice off by default
        assert!(matches!(
            engine.evaluate("voice.capture", false, false, 0.0),
            PolicyDecision::Deny(_)
        ));
        // Budget exceeded blocks AI calls
        assert!(matches!(
            engine.evaluate("ai.node_edit", true, false, 1.5),
            PolicyDecision::Deny(_)
        ));
        // Immersive issues single-use AutoApplyToken for safe mutating action
        let dec = engine.evaluate("autopilot.soft", false, true, 0.0);
        let PolicyDecision::AutoApply(tok) = dec else {
            panic!("expected AutoApply in Immersive mode, got {dec:?}");
        };
        assert!(engine.consume_token(&tok));
        assert!(!engine.consume_token(&tok));

        // Emergency demote drops immediately to Copilot (matching presence_mode.py:39-79)
        let msg = engine.emergency_demote();
        assert!(msg.contains("Copilot"));
        assert_eq!(engine.config.mode, ExperienceMode::Copilot);
        assert!(!engine.recent_audit(10).is_empty());
    }

    #[test]
    fn memory_redacts_secrets_and_paths_and_clears_author_profile() {
        let dirty = "token Bearer secret-xyz sk-1234567890abcdef at C:\\Users\\Alice\\repo and /Users/Bob/doc";
        let clean = redact_memory_text(dirty);
        assert!(!clean.contains("secret-xyz"));
        assert!(!clean.contains("sk-1234567890abcdef"));
        assert!(!clean.contains("Alice"));
        assert!(!clean.contains("Bob"));
        assert!(clean.contains("[REDACTED]"));

        let tmp = tempfile::tempdir().unwrap();
        let profile_path = tmp.path().join("author_profile.json");
        let mut mem = MemoryStore::with_author_path(profile_path.clone());
        mem.record_slash("/why", true);
        assert!(profile_path.exists());
        mem.clear_author_profile().unwrap();
        assert!(!profile_path.exists());
        assert!(mem.author.slash_frequency.is_empty());
    }

    #[test]
    fn reversible_patch_and_conflict_guard_detect_divergence() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        let vid = store.bundle.vocab[0].id.clone();
        let old_term = store.bundle.vocab[0].term.clone();
        let patch = CoursePatch::FieldPatch {
            target_kind: "vocab".to_string(),
            target_id: vid.clone(),
            field: "term".to_string(),
            before: serde_json::json!(old_term),
            after: serde_json::json!("Selam"),
        };

        let snap = TransactionSnapshot::capture(&store.bundle, "rename term");
        snap.apply_patch_atomic(&mut store, &patch).unwrap();
        assert_eq!(store.bundle.vocab[0].term, "Selam");

        // Precondition fails now because bundle changed
        assert!(snap.verify_precondition(&store.bundle).is_err());

        // Revert patch restores exact original term
        patch.revert(&mut store.bundle).unwrap();
        assert_eq!(store.bundle.vocab[0].term, old_term);

        // ConflictGuard detects mutation
        let mut guard = ConflictGuard::default();
        let sec_id = store.bundle.sections[0].id.clone();
        guard.acquire(&sec_id, "job-1", &store.bundle).unwrap();
        assert!(guard.acquire(&sec_id, "job-2", &store.bundle).is_err());
        store.bundle.sections[0].name.push_str(" edited");
        assert!(guard.verify_unchanged(&sec_id, &store.bundle).is_err());
    }

    #[test]
    fn context_bus_escalating_defer_and_three_state_circuit_breaker() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bus = ContextBus::default();
        let defer_path = tmp.path().join("defer.json");
        bus.attach_defer_store(defer_path.clone());

        // Escalating defer: 1 -> 2 -> 3 -> 4 (archived)
        for expected in 1..=4 {
            bus.defer_suggestion("sug-1");
            assert_eq!(bus.defer_count("sug-1"), expected);
            assert!(bus.is_deferred("sug-1"));
        }
        assert!(defer_path.exists());

        // Purge resolved drops absent IDs
        let active: HashSet<String> = HashSet::new();
        assert_eq!(bus.purge_resolved(&active), 1);
        assert!(!bus.is_deferred("sug-1"));

        // 3-state circuit breaker: Closed -> Open -> HalfOpen -> Open -> Reset
        assert_eq!(bus.circuit_state("skill.ai"), CircuitState::Closed);
        bus.record_skill_failure("skill.ai");
        bus.record_skill_failure("skill.ai");
        assert_eq!(bus.circuit_state("skill.ai"), CircuitState::Closed);
        bus.record_skill_failure("skill.ai");
        assert_eq!(bus.circuit_state("skill.ai"), CircuitState::Open);
        assert!(bus.allow_skill_call("skill.ai").is_err());

        bus.force_half_open("skill.ai");
        assert_eq!(bus.circuit_state("skill.ai"), CircuitState::HalfOpen);
        bus.record_skill_failure("skill.ai");
        assert_eq!(bus.circuit_state("skill.ai"), CircuitState::Open);

        bus.reset_all_circuits();
        assert_eq!(bus.circuit_state("skill.ai"), CircuitState::Closed);
    }

    #[test]
    fn slash_commands_cover_43_plus_and_route_cleanly() {
        assert!(
            SLASH_COMMANDS.len() >= 43,
            "expected >=43 slash commands, got {}",
            SLASH_COMMANDS.len()
        );
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        for (cmd_spec, _) in SLASH_COMMANDS {
            let base = cmd_spec.split_whitespace().next().unwrap();
            let routed = route_user_intent(base, &store);
            assert!(
                !matches!(routed, RoutedIntent::Unknown(_)),
                "slash command {base} fell through to Unknown"
            );
        }

        // Verify S-04 confirm gate on write intents
        assert!(route_user_intent_meta("/fix", &store).requires_confirm_s04);
        assert!(!route_user_intent_meta("/help", &store).requires_confirm_s04);
    }

    #[test]
    fn deterministic_skills_outline_pos_png_voice_and_save_pipeline() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        // Outline skill
        let sec_id = store.bundle.sections[0].id.clone();
        let (u_cnt, l_cnt) = apply_outline_to_section(
            &mut store,
            &sec_id,
            "- 单元 A\n  - 课时 A1\n  - 课时 A2\n## 单元 B\n### 课时 B1",
        )
        .unwrap();
        assert_eq!((u_cnt, l_cnt), (2, 3));

        // POS skill
        store.bundle.vocab[0]
            .extra
            .insert("pos".to_string(), serde_json::json!("particle"));
        let pos_sugs = run_pos_skill(&store.bundle);
        assert!(pos_sugs.iter().any(|p| p.suggested_pos == "determiner"));

        // Screenshot PNG encoder
        let rgba = vec![255u8; 2 * 2 * 4];
        let url = encode_rgba_to_png_data_url(2, 2, &rgba).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));

        // Voice clamp
        let long = "a".repeat(800);
        assert_eq!(clamp_transcript(&long).len(), TRANSCRIPT_MAX_CHARS);

        // Save pipeline & Goal sandbox conflict detection
        let res = run_save_pipeline(&mut store, &NativeCourseValidator, true, true);
        assert!(res.save_brief.is_some());
        let plan = build_goal_plan("补齐空课并规范词性", &store);
        assert!(!plan.steps.is_empty());
        let preview = run_goal_in_sandbox(&store, &plan);
        assert!(preview.verify_no_conflict(&store.bundle).is_ok());
        store.bundle.vocab[0].term.push('!');
        assert!(preview.verify_no_conflict(&store.bundle).is_err());
    }

    #[test]
    fn proactive_p0_validation_routes_to_open_validation_and_fix() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();
        store.last_problems.push(turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Error,
            path: "sections/section1.json".to_string(),
            message: "broken schema".to_string(),
        });

        let bus = ContextBus::default();
        let sugs = compute_proactive_suggestions(&store, &bus);
        assert!(sugs
            .iter()
            .any(|s| s.priority == Priority::P0
                && s.action == SuggestionAction::OpenValidationAndFix));

        // Observer mode suppresses proactive suggestions
        let observer = PolicyEngine::new(PolicyConfig {
            mode: ExperienceMode::Observer,
            ..PolicyConfig::default()
        });
        assert!(compute_proactive_suggestions_with_ctx(
            &store,
            &bus,
            &observer,
            &SuggestionContext::default()
        )
        .is_empty());
    }
}
