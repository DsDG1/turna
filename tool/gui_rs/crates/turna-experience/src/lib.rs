pub mod autopilot;
pub mod context_bus;
pub mod goal;
pub mod intent;
pub mod suggestions;

pub use autopilot::{
    normalize_bundle_in_place, preview_soft_autopilot, run_soft_autopilot, AutopilotSummary,
    SoftFixPreview,
};
pub use context_bus::{
    BackgroundJobInfo, ContextBus, ContextEvent, ExperienceMetrics, FocusSnapshot,
};
pub use goal::{
    build_goal_plan, run_goal_in_sandbox, GoalPlan, GoalSandboxPreview, GoalStep, GoalStepKind,
};
pub use intent::{
    compare_sections_summary, explain_validation_why, route_user_intent, RoutedIntent,
    SLASH_COMMANDS,
};
pub use suggestions::{compute_proactive_suggestions, Priority, Suggestion, SuggestionAction};

#[cfg(test)]
mod tests {
    use super::*;
    use turna_course_core::{init_new_course, CourseStore, NewCourseConfig};

    #[test]
    fn soft_autopilot_trims_whitespace_dedups_refs_and_supports_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        store.bundle.vocab[0].term = "  Merhaba  ".to_string();
        store.bundle.sections[0].units[0].lessons[0].prerequisite_lesson_ids = vec![
            "l-a".to_string(),
            "l-a".to_string(),
        ];

        let summary = run_soft_autopilot(&mut store);
        assert_eq!(summary.trimmed_fields, 1);
        assert_eq!(summary.deduped_refs, 1);
        assert_eq!(store.bundle.vocab[0].term, "Merhaba");
        assert_eq!(
            store.bundle.sections[0].units[0].lessons[0]
                .prerequisite_lesson_ids
                .len(),
            1
        );
        assert!(store.undo());
        assert_eq!(store.bundle.vocab[0].term, "  Merhaba  ");
    }

    #[test]
    fn proactive_suggestions_respect_defer_and_intent_router() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();
        // Make a lesson empty -> P1 suggestion
        store.bundle.sections[1].units[0].lessons[0].content.clear();

        let mut bus = ContextBus::default();
        let sugs = compute_proactive_suggestions(&store, &bus);
        assert!(sugs.iter().any(|s| s.priority == Priority::P1));

        let first_id = sugs[0].id.clone();
        bus.defer_suggestion(&first_id);
        let sugs2 = compute_proactive_suggestions(&store, &bus);
        assert!(!sugs2.iter().any(|s| s.id == first_id));

        assert_eq!(
            route_user_intent("帮我做一次课程体检", &store),
            RoutedIntent::RunHealthAudit
        );
        assert_eq!(
            route_user_intent("打开 AI 工坊", &store),
            RoutedIntent::OpenWorkshop
        );
    }

    #[test]
    fn circuit_breaker_opens_after_three_failures() {
        let mut bus = ContextBus::default();
        assert!(!bus.is_circuit_open("skill.x"));
        bus.record_skill_failure("skill.x");
        bus.record_skill_failure("skill.x");
        assert!(!bus.is_circuit_open("skill.x"));
        bus.record_skill_failure("skill.x");
        assert!(bus.is_circuit_open("skill.x"));
        bus.record_skill_success("skill.x");
        assert!(!bus.is_circuit_open("skill.x"));
    }

    #[test]
    fn soft_autopilot_new_hygiene_rules_slash_commands_and_goal_sandbox() {
        let tmp = tempfile::tempdir().unwrap();
        let _ = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut store = CourseStore::new();
        store.load(tmp.path()).unwrap();

        store.bundle.vocab[0].term = "\"\u{200B}Merhaba   dünya\"".to_string();
        store.bundle.vocab[0].tags = vec!["greeting".to_string(), "   ".to_string()];

        let summary = run_soft_autopilot(&mut store);
        assert_eq!(store.bundle.vocab[0].term, "Merhaba dünya");
        assert_eq!(store.bundle.vocab[0].tags, vec!["greeting".to_string()]);
        assert!(summary.cleaned_zero_width >= 1);
        assert!(summary.stripped_quotes >= 1);
        assert!(summary.collapsed_spaces >= 1);
        assert!(summary.dropped_empty_tags >= 1);

        assert!(matches!(
            route_user_intent("/why", &store),
            RoutedIntent::ExplainValidationWhy(_)
        ));
        assert_eq!(
            route_user_intent("/campaign", &store),
            RoutedIntent::OpenQualityCampaign
        );

        let plan = build_goal_plan("补齐空课并规范化", &store);
        assert!(!plan.steps.is_empty());
        let preview = run_goal_in_sandbox(&store, &plan);
        assert!(preview.summary.contains("沙箱预演完成"));
    }
}
