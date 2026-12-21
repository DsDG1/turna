pub mod ai_bench;
pub mod ai_genre;
pub mod ai_scope;
pub mod cache;
pub mod client;
pub mod config;
pub mod course_plan;
pub mod grounded_stats;
pub mod node_ops;
pub mod pipeline;
pub mod prompt_library;
pub mod textbook;
pub mod usage;

pub use ai_bench::{
    count_empty_translations, count_mcq_duplicate_options, count_needs_review, count_placeholders,
    find_dangling_refs, format_hygiene_line, probe_section_hygiene,
    probe_section_hygiene_with_errors, SectionHygieneReport, PLACEHOLDER,
};
pub use ai_genre::{
    find_genre_meta, genre_prompt_block, genre_tags_in_text, genre_to_template,
    parse_genre_directives, parse_genre_tag, plan_genre_batches, template_label,
    GenreBatchDirective, GenreBatchPlan, GenreTemplateMeta, GENRE_TEMPLATES,
};
pub use ai_scope::{
    format_scope_resolution, resolve_edit_scope, resolve_edit_scope_in_section, ResolvedScope,
    ScopeTarget,
};
pub use cache::{CacheStats, ResponseCache};
pub use client::{
    apply_reasoning_payload, build_response_format, looks_like_sse, parse_json_obj, AiClient,
};
pub use config::{
    find_provider_preset, friendly_http_error, migrate_deprecated_model, migrate_legacy_ai_config,
    AiConfig, AiError, AiProviderPreset, ChatMessage, ContentPart, ModelRole, SchemaStrictness,
    PROVIDER_PRESETS,
};
pub use course_plan::{
    ai_extract_syllabus_brief, ai_generate_course_plan, ai_generate_course_plan_with_context,
    ai_refine_syllabus_params, assign_deterministic_plan_ids, default_course_plans_root,
    parse_syllabus_heuristic, validate_course_plan, CoursePlan, CoursePlanParams, CoursePlanStore,
    PlannedSection, PlannedWord,
};
pub use grounded_stats::{
    compute_draft_coverage, count_pool_kinds, format_coverage_line, DraftCoverageReport,
    PoolKindCounts,
};
pub use node_ops::{
    ai_diagnose_error, ai_diagnose_error_stream, ai_edit_lesson, ai_edit_section, ai_edit_unit,
    ai_fix_node_problems_with_hint, ai_fix_section_problems, ai_rewrite_item,
    build_problem_fix_instruction, build_quality_campaign_items,
    build_quality_campaign_items_filtered, group_problems_by_node, group_problems_for_fix,
    redact_local_paths, regenerate_lesson_in_section, regenerate_unit_in_section, NodeProblemGroup,
    QualityCampaignItem,
};
pub use pipeline::{
    ai_fill_empty_lessons, ai_fill_listening_gaps, ai_fill_needs_review,
    apply_rule_based_resource_fix, build_quality_fix_hint_for_dimension,
    build_quality_fix_hint_for_report_dimension, collect_listening_gaps,
    collect_needs_review_targets, evaluate_lesson_balance, evaluate_unit_spiral,
    find_deleted_node_ids, initial_pipeline_steps, llm_edit_deleted_nodes, run_generation_pipeline,
    run_generation_pipeline_resumable, run_generation_pipeline_with_progress,
    score_section_quality, score_section_quality_with_errors, section_json_schema,
    template_and_interaction_schema_block, validate_section_with_native, ContentQualityIssue,
    DeletedNodeIds, DraftGenerationRequest, GenerationMode, GenerationSummary, LessonBalanceReport,
    ListeningGap, PipelineResult, PipelineResumeState, PipelineStep, QualityDimensionScore,
    QualityReport, StepStatus, UnitSpiralReport, UnsurfacedWord,
};
pub use prompt_library::{
    resolve_extraction_block_key, KnowledgePromptTemplates, PromptLibrary, PromptTemplate,
    EXTRACTION_PROMPT_BLOCKS, PYTHON_EXTRACTION_PROMPT_BLOCKS,
};
pub use textbook::{
    analyze_extraction_quality, build_section_from_chapter, classify_document_with_ai,
    convert_chapters_to_sections, default_workshop_root, extract_chapter_knowledge,
    extract_chapter_knowledge_with_preset, extract_chapters_concurrent,
    extract_chapters_concurrent_with_progress, load_last_project_id, load_source_text,
    merge_extracted_knowledge, profile_document, promote_plain_headings,
    reextract_chapter_by_quality, reextract_knowledge_targeted, save_last_project_id,
    slice_chapter_windows, slugify, split_chapters_auto, Chapter, ChapterExtractionQuality,
    DocumentKind, DocumentProfile, ExtractionContext, ExtractionQualitySummary, KnowledgeItem,
    TextbookPreset, TextbookPresetSpec, TextbookProject, WorkshopStage,
};
pub use usage::{
    estimate_cost, estimate_cost_cny_usd, estimate_tokens_from_text, price_per_million_cny,
    price_per_million_usd, pricing_for_model, ModelPricing, UsageSnapshot, UsageSummary,
    UsageTracker, USD_TO_CNY,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cache_key_validated_hit_and_eviction() {
        let cache = ResponseCache::new(4);
        let msgs = vec![ChatMessage::user("hello")];
        let k1 = ResponseCache::cache_key("deepseek-v4.1-pro", &msgs, None);
        let k2 = ResponseCache::cache_key("deepseek-v4.1-pro", &msgs, None);
        assert_eq!(k1, k2);
        assert!(cache.get(&k1).is_none());
        cache.put(k1.clone(), "corrupt-not-json".to_string());
        assert!(cache
            .get_validated(&k1, |s| parse_json_obj(s).is_ok())
            .is_none());
        cache.put(k1.clone(), r#"{"ok":true}"#.to_string());
        assert_eq!(
            cache
                .get_validated(&k1, |s| parse_json_obj(s).is_ok())
                .as_deref(),
            Some(r#"{"ok":true}"#)
        );
        let st = cache.stats();
        assert_eq!(st.hits, 1);
        assert_eq!(st.misses, 2);
    }

    #[test]
    fn config_migration_reasoning_and_friendly_errors() {
        let mut cfg = AiConfig {
            provider_id: "kimi".to_string(),
            model_chat: "deepseek-chat".to_string(),
            model_json: "mimo-v2-flash".to_string(),
            reasoning: true,
            ..Default::default()
        };
        assert!(migrate_legacy_ai_config(&mut cfg));
        assert_eq!(cfg.provider_id, "moonshot");
        assert_eq!(cfg.model_chat, "deepseek-v4.1-flash");
        assert_eq!(cfg.model_json, "mimo-v2.6-pro");

        let mut p1 = json!({"model": "mimo-v2.6-pro"});
        apply_reasoning_payload(&mut p1, &cfg, "mimo-v2.6-pro");
        assert_eq!(p1["thinking"]["type"], "enabled");

        let mut p2 = json!({"model": "deepseek-v4.1-pro"});
        apply_reasoning_payload(&mut p2, &cfg, "deepseek-v4.1-pro");
        assert_eq!(p2["reasoning_effort"], "high");

        let msg = friendly_http_error(429, r#"{"error":{"message":"rate limit"}}"#);
        assert!(msg.contains("限流") && msg.contains("rate limit"));
    }

    #[test]
    fn persistent_usage_tracker_today_vs_total_and_cny() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("usage.jsonl");
        {
            let t = UsageTracker::with_log_path(path.clone());
            t.record("deepseek-v4.1-pro", 1_000_000, 1_000_000);
            t.record_failure("deepseek-v4.1-pro");
            let sum = t.summary();
            assert_eq!(sum.today.success_count, 1);
            assert_eq!(sum.today.fail_count, 1);
            assert!(sum.today.estimated_cost_usd > 1.0);
            assert!(sum.today.estimated_cost_cny > 7.0);
        }
        // Reload from disk
        let reloaded = UsageTracker::with_log_path(path.clone());
        let sum2 = reloaded.summary();
        assert_eq!(sum2.total.requests, 2);
        assert_eq!(sum2.total.success_count, 1);
        assert_eq!(sum2.total.fail_count, 1);
        reloaded.reset();
        assert_eq!(reloaded.summary().total.requests, 0);
    }

    #[test]
    fn parse_json_strips_markdown_fences() {
        let raw = "```json\n{\"id\": \"sec-1\", \"name\": \"Greetings\"}\n```";
        let v = parse_json_obj(raw).unwrap();
        assert_eq!(v["id"], "sec-1");
    }

    #[test]
    fn document_profile_detects_syllabus_and_grammar() {
        let syl = profile_document("土耳其语课程大纲\n教学目标：A1 can-do\nÜnite 1: Selamlaşma");
        assert_eq!(syl.kind, DocumentKind::Syllabus);
        assert!(syl.confidence >= 0.45);

        let gram = profile_document("土耳其语语法与动词变位 (conjugation, ekler)");
        assert_eq!(gram.kind, DocumentKind::Grammar);
    }

    #[test]
    fn split_chapters_atx_first_turkish_slugify_and_windows_slice() {
        assert_eq!(slugify("Ünite 1: Çay ve Kahve"), "unite-1-cay-ve-kahve");
        let doc = "# Book Title\n\nÜnite 1: Merhaba\nSelamlaşma diyaloğu.\n\nÜnite 2: Çay\nKafede sipariş.";
        let chapters = split_chapters_auto(doc);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].slug, "unite-1-merhaba");

        // ATX-first: bold text inside Markdown chapters MUST NOT split into extra chapters
        let md_doc = "## Chapter 1\n**Note**\nText A\n\n## Chapter 2\n**Tip**\nText B";
        let md_chapters = split_chapters_auto(md_doc);
        assert_eq!(md_chapters.len(), 2);

        let long_text = (0..20)
            .map(|i| format!("Paragraph {i}: Merhaba nasılsınız teşekkürler."))
            .collect::<Vec<_>>()
            .join("\n\n");
        let wins = slice_chapter_windows(&long_text, 120, 30);
        assert!(wins.len() > 2);
    }

    #[test]
    fn knowledge_merger_dedups_with_turkish_folding() {
        let ch = Chapter {
            idx: 1,
            level: 2,
            title: "Ünite 1".to_string(),
            slug: "unite-1".to_string(),
            markdown: String::new(),
        };
        let merged = merge_extracted_knowledge(
            &ch,
            vec![
                KnowledgeItem {
                    id: String::new(),
                    kind: "vocab".to_string(),
                    term: "İstanbul".to_string(),
                    translation: "伊斯坦布尔".to_string(),
                    notes: String::new(),
                    chapter_idx: 1,
                    selected: true,
                },
                KnowledgeItem {
                    id: String::new(),
                    kind: "vocab".to_string(),
                    term: "istanbul".to_string(),
                    translation: "伊斯坦布尔".to_string(),
                    notes: String::new(),
                    chapter_idx: 1,
                    selected: true,
                },
            ],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, "ch-unite-1-w001");
    }

    #[test]
    fn course_plan_auto_populates_introduced_in_section_and_deterministic_ids() {
        let mut plan = parse_syllabus_heuristic(
            "Ünite 1: Selam\n问候与自我介绍\n\nÜnite 2: Kafe\n点单",
            &CoursePlanParams::default(),
        );
        assert_eq!(plan.sections.len(), 2);
        plan.global_vocab.push(PlannedWord {
            id: "tmp-1".to_string(),
            term: "Merhaba".to_string(),
            translation: "你好".to_string(),
            pos: "interj".to_string(),
            introduced_in_section: String::new(), // blank! must be inferred from sections[0].new_word_ids
        });
        plan.sections[0].new_word_ids.push("tmp-1".to_string());
        plan.sections[1].review_word_ids.push("tmp-1".to_string());
        assign_deterministic_plan_ids(&mut plan);
        assert_eq!(plan.global_vocab[0].id, "w-merhaba-001");
        assert_eq!(plan.global_vocab[0].introduced_in_section, "sec-01");
        assert_eq!(plan.sections[1].review_word_ids[0], "w-merhaba-001");
        let warns = validate_course_plan(&plan);
        assert!(warns.is_empty(), "unexpected warnings: {warns:?}");
    }

    #[test]
    fn rule_fix_grounded_coverage_path_redaction_and_quality_scoring() {
        let mut sec: turna_course_core::Section = serde_json::from_value(json!({
            "id": "sec-test",
            "name": "Test",
            "units": [{
                "id": "u1",
                "name": "U1",
                "lessons": [{
                    "id": "l1",
                    "name": "Empty",
                    "template": "intro",
                    "content": {
                        "stages": [{
                            "id": "",
                            "name": "S1",
                            "items": [{
                                "runtimeType": "multipleChoice",
                                "prompt": "Merhaba 是什么意思？",
                                "options": ["你好", "再见", "谢谢"],
                                "correctIndex": 99,
                                "correctAnswer": "你好",
                                "wordId": "w-merhaba"
                            }]
                        }]
                    }
                }]
            }]
        }))
        .unwrap();
        let pool = json!({
            "vocab": [
                {"id": "w-merhaba", "term": "Merhaba", "translation": "你好"},
                {"id": "w-cay", "term": "çay", "translation": "茶"}
            ]
        });
        assert_eq!(count_pool_kinds(&pool).vocab, 2);
        let fixed = apply_rule_based_resource_fix(&mut sec, &pool);
        assert!(
            fixed >= 3,
            "expected id, correctAnswer, correctIndex, and hydrated word fixes"
        );
        let cov = compute_draft_coverage(&sec, &pool);
        assert_eq!(cov.pool_total, 2);
        assert_eq!(cov.covered_count, 1);
        assert_eq!(cov.missing_terms, vec!["çay".to_string()]);

        let redacted = redact_local_paths(
            "Err at D:/program/Turna/a.json and C:\\Users\\Me\\x.txt with sk-1234567890abcdef",
        );
        assert!(!redacted.contains("D:/program"));
        assert!(!redacted.contains("C:\\Users"));
        assert!(!redacted.contains("sk-1234567890"));
    }
}
