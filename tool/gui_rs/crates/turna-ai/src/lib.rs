pub mod cache;
pub mod client;
pub mod config;
pub mod course_plan;
pub mod node_ops;
pub mod pipeline;
pub mod textbook;
pub mod usage;

pub use cache::{CacheStats, ResponseCache};
pub use client::{parse_json_obj, AiClient};
pub use config::{AiConfig, AiError, ChatMessage, ModelRole, SchemaStrictness};
pub use course_plan::{
    ai_generate_course_plan, assign_deterministic_plan_ids, parse_syllabus_heuristic,
    validate_course_plan, CoursePlan, CoursePlanParams, CoursePlanStore, PlannedSection,
    PlannedWord,
};
pub use node_ops::{
    ai_diagnose_error, ai_edit_lesson, ai_edit_section, ai_fix_section_problems, ai_rewrite_item,
    build_quality_campaign_items, redact_local_paths, QualityCampaignItem,
};
pub use pipeline::{
    initial_pipeline_steps, run_generation_pipeline, score_section_quality, section_json_schema,
    validate_section_with_native, DraftGenerationRequest, GenerationMode, PipelineResult,
    PipelineStep, QualityDimensionScore, QualityReport, StepStatus,
};
pub use textbook::{
    analyze_extraction_quality, extract_chapter_knowledge, load_source_text,
    merge_extracted_knowledge, profile_document, promote_plain_headings, slice_chapter_windows,
    slugify, split_chapters_auto, Chapter, DocumentKind, DocumentProfile,
    ExtractionQualitySummary, KnowledgeItem, TextbookProject, WorkshopStage,
};
pub use usage::{UsageSnapshot, UsageTracker};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cache_key_is_deterministic_and_tracks_hits_misses() {
        let cache = ResponseCache::new(4);
        let msgs = vec![ChatMessage::user("hello")];
        let k1 = ResponseCache::cache_key("deepseek-v4.1-pro", &msgs, None);
        let k2 = ResponseCache::cache_key("deepseek-v4.1-pro", &msgs, None);
        assert_eq!(k1, k2);
        assert!(cache.get(&k1).is_none());
        cache.put(k1.clone(), r#"{"ok":true}"#.to_string());
        assert_eq!(cache.get(&k1).as_deref(), Some(r#"{"ok":true}"#));
        let st = cache.stats();
        assert_eq!(st.hits, 1);
        assert_eq!(st.misses, 1);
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
    fn split_chapters_promotes_turkish_unit_words_and_windows_slice() {
        let doc = "# Book Title\n\nÜnite 1: Merhaba\nSelamlaşma diyaloğu.\n\nÜnite 2: Çay\nKafede sipariş.";
        let chapters = split_chapters_auto(doc);
        assert_eq!(chapters.len(), 2);
        assert!(chapters[0].title.contains("Ünite 1"));
        assert!(chapters[1].title.contains("Ünite 2"));

        let long_text = (0..20)
            .map(|i| format!("Paragraph {i}: Merhaba nasılsınız teşekkürler."))
            .collect::<Vec<_>>()
            .join("\n\n");
        let wins = slice_chapter_windows(&long_text, 120, 30);
        assert!(wins.len() > 2);
    }

    #[test]
    fn knowledge_merger_dedups_and_assigns_deterministic_ids() {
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
                    term: "Merhaba".to_string(),
                    translation: "你好".to_string(),
                    notes: String::new(),
                    chapter_idx: 1,
                    selected: true,
                },
                KnowledgeItem {
                    id: String::new(),
                    kind: "vocab".to_string(),
                    term: "merhaba".to_string(),
                    translation: "您好".to_string(),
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
    fn course_plan_deterministic_ids_and_validation() {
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
            introduced_in_section: "sec-01".to_string(),
        });
        plan.sections[0].new_word_ids.push("tmp-1".to_string());
        plan.sections[1].review_word_ids.push("tmp-1".to_string());
        assign_deterministic_plan_ids(&mut plan);
        assert_eq!(plan.global_vocab[0].id, "w-merhaba-001");
        assert_eq!(plan.sections[1].review_word_ids[0], "w-merhaba-001");
        let warns = validate_course_plan(&plan);
        assert!(warns.is_empty(), "unexpected warnings: {warns:?}");
    }

    #[test]
    fn quality_scoring_flags_empty_lessons() {
        let sec: turna_course_core::Section = serde_json::from_value(json!({
            "id": "sec-test",
            "name": "Test",
            "units": [{
                "id": "u1",
                "name": "U1",
                "lessons": [{
                    "id": "l1",
                    "name": "Empty",
                    "content": {}
                }]
            }]
        }))
        .unwrap();
        let q = score_section_quality(&sec);
        assert_eq!(q.empty_lessons, 1);
        assert!(q.mean < 0.5);
    }
}
