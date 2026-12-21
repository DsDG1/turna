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
    let openai_cfg = AiConfig {
        provider_id: "openai".to_string(),
        base_url: "https://api.openai.com/v1".to_string(),
        reasoning: false,
        ..Default::default()
    };
    let mut payload = json!({ "model": "gpt-4o-mini" });
    apply_reasoning_payload(&mut payload, &openai_cfg, "gpt-4o-mini");
    assert!(payload.get("thinking").is_none());
    assert!(payload.get("reasoning_effort").is_none());

    let ollama_cfg = AiConfig {
        provider_id: "ollama".to_string(),
        base_url: "http://127.0.0.1:11434/v1".to_string(),
        reasoning: false,
        ..Default::default()
    };
    let mut ollama_payload = json!({ "model": "qwen2.5" });
    apply_reasoning_payload(&mut ollama_payload, &ollama_cfg, "qwen2.5");
    assert!(ollama_payload.get("thinking").is_none());
    assert!(ollama_payload.get("reasoning_effort").is_none());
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
    assert_eq!(
        slugify("İstanbul Şehirleri — Öğrenme"),
        "istanbul-sehirleri-ogrenme"
    );
}

#[test]
fn redact_local_paths_scrubs_windows_both_slash_styles_and_unix() {
    let raw =
        r"Error in C:\Users\Alice\proj\file.rs and C:/Users/Bob/repo/a.json and /home/carol/app";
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
    assert_eq!(p2["reasoning_effort"], "high");
}

// ---------------------------------------------------------------------------
// Option B Full Functional Parity Tests
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Tiny deterministic HTTP/1.1 mock server for async `AiClient` parity tests.
async fn spawn_mock_server<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
where
    F: Fn(usize, &str) -> (u16, &'static str, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}/v1");
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_bg = Arc::clone(&captured);
    let counter = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let captured_c = Arc::clone(&captured_bg);
            let counter_c = Arc::clone(&counter);
            let handler_c = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;

                while let Ok(n) = sock.read(&mut tmp).await {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let hdr_str = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr_str.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                            header_end = Some(pos + 4);
                        }
                    }
                    if let Some(he) = header_end {
                        if raw.len() >= he + content_len {
                            break;
                        }
                    }
                }

                let body = header_end
                    .map(|he| String::from_utf8_lossy(&raw[he..]).to_string())
                    .unwrap_or_default();
                let idx = counter_c.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut g) = captured_c.lock() {
                    g.push(body.clone());
                }
                let (status, ct, resp_body) = handler_c(idx, &body);
                let reason = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    429 => "Too Many Requests",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    (base_url, captured)
}

fn mock_cfg(base_url: String) -> AiConfig {
    AiConfig {
        provider_id: "deepseek".to_string(),
        base_url,
        api_key: "test-key".to_string(),
        model_chat: "deepseek-v4.1-flash".to_string(),
        model_json: "deepseek-v4.1-pro".to_string(),
        temperature: 0.2,
        timeout_secs: 15,
        max_retries: 2,
        schema_strictness: SchemaStrictness::Auto,
        cache_enabled: false,
        reasoning: false,
        fill_needs_review: false,
        max_parallel_lessons: 2,
        pipeline_default_mode: "refine".to_string(),
    }
}

#[test]
fn model_alias_migration_covers_v4_and_mimo_v25() {
    assert_eq!(
        migrate_deprecated_model("deepseek-v4-flash"),
        "deepseek-v4.1-flash"
    );
    assert_eq!(
        migrate_deprecated_model("deepseek-v4-pro"),
        "deepseek-v4.1-pro"
    );
    assert_eq!(migrate_deprecated_model("mimo-v2.5-pro"), "mimo-v2.6-pro");
    assert_eq!(migrate_deprecated_model("mimo-v2.5"), "mimo-v2.6");
    assert_eq!(
        migrate_deprecated_model("my-custom-proxy-model"),
        "my-custom-proxy-model"
    );

    let mut cfg = AiConfig {
        model_chat: "deepseek-v4-flash".to_string(),
        model_json: "deepseek-v4-pro".to_string(),
        ..Default::default()
    };
    assert!(cfg.migrate_legacy());
    assert_eq!(cfg.model_chat, "deepseek-v4.1-flash");
    assert_eq!(cfg.model_json, "deepseek-v4.1-pro");

    let mut cfg2 = AiConfig {
        model_chat: "mimo-v2.5".to_string(),
        model_json: "mimo-v2.5-pro".to_string(),
        ..Default::default()
    };
    assert!(cfg2.migrate_legacy());
    assert_eq!(cfg2.model_chat, "mimo-v2.6");
    assert_eq!(cfg2.model_json, "mimo-v2.6-pro");
}

#[test]
fn should_send_reasoning_auto_infers_deepseek_hosts() {
    let ds = AiConfig {
        base_url: "https://api.deepseek.com/v1".to_string(),
        reasoning: false,
        ..Default::default()
    };
    assert!(ds.is_deepseek_host());
    assert!(ds.should_send_reasoning());
    assert!(!ds.should_send_reasoning_with_override(Some(false)));

    let ds_sub = AiConfig {
        base_url: "https://beta.deepseek.com:443/v1".to_string(),
        reasoning: false,
        ..Default::default()
    };
    assert!(ds_sub.is_deepseek_host());
    assert!(ds_sub.should_send_reasoning());

    let oai = AiConfig {
        provider_id: "openai".to_string(),
        base_url: "https://api.openai.com/v1".to_string(),
        reasoning: false,
        ..Default::default()
    };
    assert!(!oai.is_deepseek_host());
    assert!(!oai.should_send_reasoning());

    let spoof = AiConfig {
        base_url: "https://evil-deepseek.com/v1".to_string(),
        reasoning: false,
        ..Default::default()
    };
    assert!(!spoof.is_deepseek_host());
    assert!(!spoof.should_send_reasoning());
}

#[test]
fn chat_message_multimodal_parts_serialization_and_api_value() {
    let plain = ChatMessage::user("Merhaba");
    assert!(plain.parts.is_none());
    let plain_wire = plain.to_api_value();
    assert_eq!(plain_wire, json!({ "role": "user", "content": "Merhaba" }));

    // Backward-compatible deserialization without `parts`
    let legacy: ChatMessage =
        serde_json::from_value(json!({ "role": "assistant", "content": "Selam" })).unwrap();
    assert_eq!(legacy.content, "Selam");
    assert!(legacy.parts.is_none());

    let mm = ChatMessage::user_multimodal(vec![
        ContentPart::Text {
            text: "请看截图".to_string(),
        },
        ContentPart::ImageUrl {
            url: "data:image/png;base64,AAAA".to_string(),
        },
    ]);
    assert_eq!(mm.content, "请看截图");
    assert_eq!(mm.parts.as_ref().unwrap().len(), 2);
    let wire = mm.to_api_value();
    assert_eq!(wire["role"], "user");
    assert_eq!(wire["content"][0]["type"], "text");
    assert_eq!(wire["content"][1]["type"], "image_url");
    assert_eq!(
        wire["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
}

#[test]
fn native_cny_pricing_and_ascii_non_ascii_token_estimation() {
    assert_eq!(
        price_per_million_cny("deepseek-v4.1-flash"),
        Some((0.5, 2.0))
    );
    assert_eq!(price_per_million_cny("deepseek-v4.1-pro"), Some((2.0, 8.0)));
    assert_eq!(price_per_million_cny("mimo-v2.6-pro"), Some((1.0, 4.0)));
    assert_eq!(price_per_million_cny("mimo-v2.6"), Some((0.5, 2.0)));
    assert_eq!(price_per_million_cny("unknown-local-model"), None);
    assert_eq!(price_per_million_cny("ollama-qwen:7b"), None);

    let p = pricing_for_model("deepseek-v4.1-flash").unwrap();
    assert_eq!(p.currency, "CNY");
    assert_eq!(p.input_per_million, 0.5);
    assert_eq!(p.output_per_million, 2.0);

    assert_eq!(estimate_tokens_from_text(""), 0);
    // 8 ASCII chars -> 8 / 4.0 = 2
    assert_eq!(estimate_tokens_from_text("abcdefgh"), 2);
    // 4 CJK chars -> 4 / 2.0 = 2
    assert_eq!(estimate_tokens_from_text("你好世界"), 2);
    // 4 ASCII + 2 CJK -> 1.0 + 1.0 = 2
    assert_eq!(estimate_tokens_from_text("abcd你好"), 2);
}

#[test]
fn deepseek_reasoning_sends_both_fields_and_schema_off_sends_json_object() {
    let ds_cfg = AiConfig {
        provider_id: "deepseek".to_string(),
        reasoning: true,
        ..Default::default()
    };
    let mut payload = json!({ "model": "deepseek-v4.1-pro" });
    apply_reasoning_payload(&mut payload, &ds_cfg, "deepseek-v4.1-pro");
    assert_eq!(payload["reasoning_effort"], "high");
    assert_eq!(payload["thinking"], json!({ "type": "enabled" }));

    let schema = section_json_schema();
    assert_eq!(
        build_response_format(SchemaStrictness::Off, Some(&schema)),
        Some(json!({ "type": "json_object" }))
    );
    assert_eq!(
        build_response_format(SchemaStrictness::Auto, Some(&schema)).unwrap()["type"],
        "json_schema"
    );

    assert!(looks_like_sse("data: {\"choices\":[]}"));
    assert!(looks_like_sse("  data: [DONE]"));
    assert!(!looks_like_sse(
        "{\"choices\":[{\"message\":{\"content\":\"hi\"}}]}"
    ));
}

#[tokio::test]
async fn chat_stream_handles_non_sse_text_plain_stream_options_400_and_429_retry() {
    let (base_url, captured) = spawn_mock_server(|idx, _body| match idx {
        0 => (
            400,
            "application/json",
            r#"{"error":{"message":"unknown field stream_options"}}"#.to_string(),
        ),
        1 => (
            429,
            "application/json",
            r#"{"error":{"message":"rate limit exceeded"}}"#.to_string(),
        ),
        _ => (
            200,
            "text/plain",
            r#"{"choices":[{"message":{"content":"Merhaba!"}}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#
                .to_string(),
        ),
    })
    .await;

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);
    let mut chunks = Vec::new();
    let reply = client
        .chat_stream(
            &cfg,
            ModelRole::Chat,
            &[ChatMessage::user("hi")],
            None,
            |c| chunks.push(c.to_string()),
        )
        .await
        .unwrap();

    assert_eq!(reply, "Merhaba!");
    assert_eq!(chunks, vec!["Merhaba!"]);
    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[0].contains("stream_options"));
    assert!(!reqs[1].contains("stream_options"));
    assert!(!reqs[2].contains("stream_options"));
}

#[tokio::test]
async fn chat_multimodal_messages_preserves_history_and_retries_503() {
    let (base_url, captured) = spawn_mock_server(|idx, _body| match idx {
        0 => (
            503,
            "application/json",
            r#"{"error":{"message":"temporarily unavailable"}}"#.to_string(),
        ),
        _ => (
            200,
            "application/json",
            r#"{"choices":[{"message":{"content":"I see a café menu"}}]}"#.to_string(),
        ),
    })
    .await;

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);
    let msgs = vec![
        ChatMessage::system("You are a tutor."),
        ChatMessage::user("We are learning café words."),
        ChatMessage::assistant("Great! Show me the menu."),
        ChatMessage::user_multimodal(vec![
            ContentPart::Text {
                text: "What is on this photo?".to_string(),
            },
            ContentPart::ImageUrl {
                url: "data:image/png;base64,iVBORw0KGgo=".to_string(),
            },
        ]),
    ];

    let reply = client
        .chat_multimodal_messages(&cfg, &msgs, None)
        .await
        .unwrap();
    assert_eq!(reply, "I see a café menu");

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    let sent: serde_json::Value = serde_json::from_str(&reqs[1]).unwrap();
    let sent_msgs = sent["messages"].as_array().unwrap();
    assert_eq!(sent_msgs.len(), 4);
    assert_eq!(sent_msgs[1]["content"], "We are learning café words.");
    assert_eq!(sent_msgs[3]["content"][1]["type"], "image_url");
}

#[test]
fn response_cache_disk_mirror_persists_validates_and_clears() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("ai_cache");
    let msgs = vec![ChatMessage::user("cache me")];
    let key = ResponseCache::cache_key("deepseek-v4.1-pro", &msgs, None);

    {
        let c1 = ResponseCache::with_disk_dir(dir.clone());
        c1.put(key.clone(), r#"{"ok":true}"#.to_string());
        assert_eq!(c1.stats().disk_writes, 1);
        assert!(dir.join(format!("{key}.json")).is_file());
        c1.clear(); // drops memory only
    }

    // Reopen fresh cache from same disk dir -> hits disk mirror!
    let c2 = ResponseCache::with_disk_dir(dir.clone());
    assert_eq!(
        c2.get_validated(&key, |s| parse_json_obj(s).is_ok())
            .as_deref(),
        Some(r#"{"ok":true}"#)
    );
    assert_eq!(c2.stats().hits, 1);

    // Clear disk files
    c2.clear_disk();
    assert!(!dir.join(format!("{key}.json")).exists());
}

#[test]
fn ai_scope_resolves_ordinals_runtime_types_and_explicit_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let mut bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    if bundle.sections[0].units[0].lessons.len() < 2 {
        let mut l2 = bundle.sections[0].units[0].lessons[0].clone();
        l2.id = "s1-u1-l2".to_string();
        l2.name = "Lesson 2".to_string();
        bundle.sections[0].units[0].lessons.push(l2);
    }
    let first_lesson_id = bundle.sections[0].units[0].lessons[0].id.clone();
    let second_lesson_id = bundle.sections[0].units[0].lessons[1].id.clone();
    let first_unit_id = bundle.sections[0].units[0].id.clone();

    let r_l2 = resolve_edit_scope("把第2课改简单一点", &bundle);
    assert_eq!(r_l2.targets.len(), 1);
    assert_eq!(r_l2.targets[0].kind, "lesson");
    assert_eq!(r_l2.targets[0].id, second_lesson_id);
    assert!(!r_l2.needs_confirm);

    let r_u1 = resolve_edit_scope("重写第1单元", &bundle);
    assert_eq!(r_u1.targets[0].kind, "unit");
    assert_eq!(r_u1.targets[0].id, first_unit_id);

    let r_mcq = resolve_edit_scope("润色所有选择题的干扰项", &bundle);
    assert!(!r_mcq.targets.is_empty());
    assert!(r_mcq.targets.iter().all(|t| t.kind == "item"));

    let r_exp = resolve_edit_scope(&format!("修改 {first_lesson_id} 的例句"), &bundle);
    assert_eq!(r_exp.targets[0].kind, "lesson");
    assert_eq!(r_exp.targets[0].id, first_lesson_id);
    assert!(r_exp.confidence >= 0.9);

    let r_fb = resolve_edit_scope("整体润色一下语气", &bundle);
    assert_eq!(r_fb.targets[0].kind, "section");
    assert!(r_fb.needs_confirm);
    assert!(format_scope_resolution(&r_l2).contains("将修改："));
}

#[test]
fn ai_genre_parses_multi_template_directives_and_plans_batches() {
    let prompt = "[guide] 字母与元音和谐；[intro] 问候词汇；[dialogue] 咖啡馆；[listening] 听音；[reading] 短文；[practice] 句型；[review] 复习；[mastery] 测验";
    assert_eq!(parse_genre_tag(prompt).as_deref(), Some("[guide]"));
    let tags = genre_tags_in_text(prompt);
    assert_eq!(tags.len(), 8);
    assert_eq!(genre_to_template("[dialogue]"), "dialogue");
    assert_eq!(genre_to_template("guide"), "guide");
    assert_eq!(template_label("listening"), "听力训练");

    let plan = plan_genre_batches(prompt, "intro");
    assert!(plan.is_multi_template);
    assert_eq!(plan.directives.len(), 8);
    assert_eq!(plan.directives[0].template, "guide");
    assert_eq!(plan.directives[0].topic_segment, "字母与元音和谐");
    assert_eq!(plan.directives[2].template, "dialogue");
    assert_eq!(
        plan.lesson_templates_for_count(3),
        vec!["guide", "intro", "dialogue"]
    );
    assert!(genre_prompt_block().contains("[dialogue]"));
}

#[test]
fn ai_bench_and_rule_based_stub_synthesis_parity() {
    let mut sec: turna_course_core::Section = serde_json::from_value(json!({
        "id": "sec-stub",
        "name": "Stub Test",
        "units": [{
            "id": "u1",
            "name": "U1",
            "lessons": [{
                "id": "l1",
                "name": "L1",
                "template": "intro",
                "content": {
                    "subLessons": [{
                        "id": "sl1",
                        "stages": [{
                            "id": "st1",
                            "items": [
                                { "id": "i1", "runtimeType": "showWord", "wordId": "w-dangling", "context": "elma" },
                                { "id": "i2", "runtimeType": "translateSentence", "source": "欢迎", "expected": "Hoş geldiniz", "expressionId": "e-dangling", "grammarPointId": "g-dangling" }
                            ]
                        }]
                    }]
                }
            }]
        }]
    }))
    .unwrap();

    // Before rule fix: 3 dangling refs
    let h_before = probe_section_hygiene(&sec);
    assert_eq!(h_before.dangling_ref_count, 3);
    assert!(!h_before.ok);

    // Apply rule-based resource fix with empty pool -> synthesizes `[待补]` + `["auto-fix", "needs-review"]` stubs!
    let fixes = apply_rule_based_resource_fix(&mut sec, &json!({}));
    assert_eq!(fixes, 3);

    let h_after = probe_section_hygiene(&sec);
    assert_eq!(h_after.dangling_ref_count, 0);
    assert_eq!(h_after.needs_review_count, 3);
    assert!(h_after.placeholder_count >= 2);
    assert!(h_after.ok);
    assert!(format_hygiene_line(&h_after).contains("dangling=0"));
}

#[test]
fn score_section_quality_parity_and_unit_spiral_and_deleted_node_ids() {
    let sec: turna_course_core::Section = serde_json::from_value(json!({
        "id": "sec-q",
        "name": "Quality Test",
        "level": "A1",
        "words": [
            { "id": "w1", "term": "merhaba", "translation": "你好", "tags": [] },
            { "id": "w2", "term": "teşekkürler", "translation": "[待补]", "tags": ["needs-review"] }
        ],
        "units": [{
            "id": "u1",
            "name": "U1",
            "lessons": [
                {
                    "id": "l1",
                    "name": "L1",
                    "template": "intro",
                    "content": {
                        "stages": [{
                            "id": "st1",
                            "items": [
                                { "id": "i1", "runtimeType": "showWord", "wordId": "w1" },
                                { "id": "i2", "runtimeType": "showWord", "wordId": "w2" },
                                {
                                    "id": "i3",
                                    "runtimeType": "multipleChoice",
                                    "prompt": "merhaba 是什么意思？",
                                    "options": ["你好", "你好", "这是一个特别特别特别长的干扰选项用来测试长度异常检测"],
                                    "correctIndex": 9
                                },
                                {
                                    "id": "i4",
                                    "runtimeType": "translateSentence",
                                    "source": "很长的句子",
                                    "expected": "bir iki üç dört beş altı yedi sekiz dokuz on"
                                },
                                {
                                    "id": "i5",
                                    "runtimeType": "listenAndPick",
                                    "prompt": "听音",
                                    "options": ["a", "b", "c"],
                                    "correctIndex": 0
                                }
                            ]
                        }]
                    }
                },
                {
                    "id": "l2",
                    "name": "L2",
                    "template": "practice",
                    "content": {
                        "stages": [{
                            "id": "st2",
                            "items": [
                                { "id": "i6", "runtimeType": "translateSentence", "source": "你好", "expected": "merhaba" }
                            ]
                        }]
                    }
                }
            ]
        }]
    }))
    .unwrap();

    let report = score_section_quality(&sec);
    let dim_score = |d: &str| {
        report
            .dimensions
            .iter()
            .find(|x| x.dimension == d)
            .unwrap()
            .score
    };
    // w2 is never practiced in non-showWord items -> coverage == 0.5
    assert!((dim_score("coverage") - 0.5).abs() < 0.01);
    // Duplicate options -> distractor capped at <= 0.5
    assert!(dim_score("distractor") <= 0.5);
    // Long A1 sentence (> 8 words) -> level_fit < 1.0
    assert!(dim_score("level_fit") < 1.0);
    // Item-level listenAndPick missing audioAsset/transcript -> audio_ready < 1.0
    assert!(dim_score("audio_ready") < 1.0);
    // [待补] + needs-review -> resource_hygiene < 1.0
    assert!(dim_score("resource_hygiene") < 1.0);

    for d in [
        "coverage",
        "balance",
        "distractor",
        "level_fit",
        "audio_ready",
        "resource_hygiene",
    ] {
        assert!(!build_quality_fix_hint_for_dimension(d).is_empty());
    }

    // Unit spiral: w1 surfaced in l2, w2 did not
    let spiral = evaluate_unit_spiral(&sec);
    assert_eq!(spiral.total_introduced, 2);
    assert_eq!(spiral.surfaced_count, 1);
    assert_eq!(spiral.unsurfaced_count, 1);
    assert_eq!(spiral.unsurfaced[0].word_id, "w2");

    // `llm_edit_deleted_nodes` must detect renamed IDs (same len!) AND deleted embedded words!
    let mut swapped_lesson_id = sec.clone();
    swapped_lesson_id.units[0].lessons[1].id = "l2-renamed".to_string();
    assert!(llm_edit_deleted_nodes(&sec, &swapped_lesson_id));

    let mut dropped_word = sec.clone();
    dropped_word.extra.insert(
        "words".to_string(),
        json!([{ "id": "w1", "term": "merhaba", "translation": "你好" }]),
    );
    assert!(llm_edit_deleted_nodes(&sec, &dropped_word));
    let del = find_deleted_node_ids(&sec, &dropped_word);
    assert_eq!(del.words, vec!["w2".to_string()]);
}

#[tokio::test]
async fn ai_fill_needs_review_and_listening_gaps_real_llm_passes() {
    let (base_url, _captured) = spawn_mock_server(|_idx, body| {
        if body.contains("词条补全助手") {
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "entries": [
                                    {
                                        "id": "w-elma",
                                        "term": "elma",
                                        "translation": "苹果",
                                        "pronunciation": "el-ma",
                                        "tags": ["food", "needs-review"]
                                    },
                                    {
                                        "id": "g-vh",
                                        "title": "元音和谐",
                                        "explanation": "后缀元音与词干最后一个元音保持前后一致",
                                        "tags": []
                                    }
                                ]
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        } else {
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "entries": [
                                    {
                                        "id": "ph1",
                                        "audioAsset": "merhaba_dialogue.mp3",
                                        "transcript": "Merhaba, nasılsınız?"
                                    },
                                    {
                                        "id": "it-lp",
                                        "audioAsset": "SHOULD_NOT_OVERWRITE.mp3",
                                        "transcript": "Bir çay lütfen."
                                    }
                                ]
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        }
    })
    .await;

    let mut sec: turna_course_core::Section = serde_json::from_value(json!({
        "id": "sec-fill",
        "name": "Fill Test",
        "words": [{ "id": "w-elma", "term": "elma", "translation": "[待补]", "tags": ["auto-fix", "needs-review"] }],
        "grammarPoints": [{ "id": "g-vh", "title": "g-vh", "explanation": "[待补]", "tags": ["auto-fix", "needs-review"] }],
        "units": [{
            "id": "u1",
            "name": "U1",
            "lessons": [{
                "id": "l1",
                "name": "L1",
                "template": "listening",
                "content": {
                    "listeningPhases": [{
                        "id": "ph1",
                        "type": "dialogue",
                        "audioAsset": "",
                        "transcript": "",
                        "items": [{
                            "id": "it-lp",
                            "runtimeType": "listenAndPick",
                            "prompt": "听音选词",
                            "audioAsset": "existing_keep.mp3",
                            "transcript": "",
                            "options": ["çay", "kahve", "su"],
                            "correctIndex": 0
                        }]
                    }]
                }
            }]
        }]
    }))
    .unwrap();

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);

    let updated = ai_fill_needs_review(&client, &cfg, &mut sec, "tr", "Chinese", None)
        .await
        .unwrap();
    assert_eq!(updated, 2);
    assert_eq!(sec.extra["words"][0]["translation"], "苹果");
    assert_eq!(sec.extra["words"][0]["pronunciation"], "el-ma");
    assert_eq!(sec.extra["words"][0]["tags"], json!(["food"]));
    assert_eq!(
        sec.extra["grammarPoints"][0]["explanation"],
        "后缀元音与词干最后一个元音保持前后一致"
    );
    assert_eq!(count_needs_review(&sec), 0);

    let lg_filled = ai_fill_listening_gaps(&client, &cfg, &mut sec, "tr", "Chinese", None)
        .await
        .unwrap();
    assert!(lg_filled >= 3);
    let ph0 = &sec.units[0].lessons[0].content["listeningPhases"][0];
    assert_eq!(ph0["audioAsset"], "merhaba_dialogue.mp3");
    assert_eq!(ph0["transcript"], "Merhaba, nasılsınız?");
    // Existing non-empty audioAsset MUST NOT be overwritten!
    assert_eq!(ph0["items"][0]["audioAsset"], "existing_keep.mp3");
    assert_eq!(ph0["items"][0]["transcript"], "Bir çay lütfen.");
}

#[tokio::test]
async fn resumable_pipeline_preserves_outline_and_skip_fix_skips_step4_and_step6() {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_trigger = Arc::clone(&cancel_flag);

    let (base_url, captured) = spawn_mock_server(move |idx, body| {
        if body.contains("规划章节教学大纲") {
            // Trigger cancellation right after outline is returned on the first run
            if idx == 0 {
                cancel_trigger.store(true, Ordering::Relaxed);
            }
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "id": "sec-res",
                                "name": "Resumable",
                                "level": "A1",
                                "words": [{"id": "w-1", "term": "merhaba", "translation": "你好", "tags": []}],
                                "units": [{
                                    "id": "u1",
                                    "name": "U1",
                                    "lessons": [{
                                        "id": "l1",
                                        "name": "L1",
                                        "template": "intro"
                                    }]
                                }]
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        } else {
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "id": "l1",
                                "name": "L1",
                                "template": "intro",
                                "content": {
                                    "subLessons": [{
                                        "id": "sl1",
                                        "name": "Sub1",
                                        "stages": [{
                                            "id": "st1",
                                            "name": "S1",
                                            "items": [{
                                                "id": "it1",
                                                "runtimeType": "showWord",
                                                "wordId": "w-1"
                                            }]
                                        }]
                                    }]
                                }
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        }
    })
    .await;

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);
    let req = DraftGenerationRequest {
        topic: "问候".to_string(),
        level: "A1".to_string(),
        unit_count: 1,
        lessons_per_unit: 1,
        template: "intro".to_string(),
        mode: GenerationMode::Refine,
        extra_prompt: String::new(),
        target_lang: "tr".to_string(),
        grounded_pool: json!({}),
        existing_course_resources: None,
        chat_context: Vec::new(),
        skip_fix: true,
        skip_explain: true,
    };

    let mut resume = PipelineResumeState::default();
    let first = run_generation_pipeline_resumable(
        &client,
        &cfg,
        &req,
        Some(&mut resume),
        Some(&cancel_flag),
        None,
    )
    .await;
    assert!(matches!(first, Err(AiError::Cancelled)));
    assert!(resume.outline.is_some());

    // Verify resume serialization roundtrip
    let serialized = serde_json::to_string(&resume).unwrap();
    let mut resume2: PipelineResumeState = serde_json::from_str(&serialized).unwrap();

    // Clear cancel and resume -> outline must be reused (not requested again!)
    cancel_flag.store(false, Ordering::Relaxed);
    let res = run_generation_pipeline_resumable(
        &client,
        &cfg,
        &req,
        Some(&mut resume2),
        Some(&cancel_flag),
        None,
    )
    .await
    .unwrap();

    assert_eq!(res.steps[0].note, "复用已保存大纲");
    assert_eq!(res.steps[3].status, StepStatus::Skipped);
    assert_eq!(res.steps[5].status, StepStatus::Skipped);

    // Check captured prompts: outline called only once, pedagogy injected, no "3-5 道"!
    let reqs = captured.lock().unwrap();
    let outline_calls = reqs
        .iter()
        .filter(|r| r.contains("规划章节教学大纲"))
        .count();
    assert_eq!(outline_calls, 1);
    assert!(reqs.iter().any(|r| r.contains("教学法与质量约束")));
    assert!(!reqs.iter().any(|r| r.contains("3-5 道")));
}

#[test]
fn grounded_stats_draft_precision_outside_pool_and_no_double_count() {
    let pool = json!({
        "vocab": [
            { "id": "w1", "term": "merhaba", "translation": "你好" },
            { "id": "w2", "term": "çay", "translation": "茶" }
        ]
    });
    let draft: turna_course_core::Section = serde_json::from_value(json!({
        "id": "sec-g",
        "name": "G",
        "words": [
            { "id": "w1", "term": "merhaba", "translation": "你好", "tags": ["new"] },
            { "id": "w-ext-1", "term": "kahve", "translation": "咖啡", "tags": ["new"] },
            { "id": "w-ext-2", "term": "su", "translation": "水", "tags": [] }
        ],
        "units": []
    }))
    .unwrap();

    let cov = compute_draft_coverage(&draft, &pool);
    assert_eq!(cov.draft_total, 3);
    assert_eq!(cov.in_pool, 1);
    assert_eq!(cov.outside_pool, 2);
    // Only outside_pool `w-ext-1` counts as `new_tagged` (pool item `w1` is NOT double-counted)
    assert_eq!(cov.new_tagged, 1);
    assert!((cov.draft_precision - (1.0 / 3.0)).abs() < 0.01);
    assert!(format_coverage_line(&cov).contains("池内命中 1/3"));
}

#[test]
fn prompt_template_spec_fields_and_python_extraction_block_interop() {
    // Deserialize Python AiPromptTemplate-shaped JSON with `extra_instructions` & `unit_count`
    let tpl: PromptTemplate = serde_json::from_value(json!({
        "name": "Py Template",
        "topic": "旅行问路",
        "level": "A2",
        "unit_count": 2,
        "lessons_per_unit": 4,
        "template": "mixed",
        "use_genre_batch": true,
        "extra_instructions": "按 [genre] 设计"
    }))
    .unwrap();
    assert_eq!(tpl.topic.as_deref(), Some("旅行问路"));
    assert_eq!(tpl.units, Some(2));
    assert_eq!(tpl.lessons_per_unit, Some(4));
    assert!(tpl.use_genre_batch);
    assert_eq!(tpl.prompt(), "按 [genre] 设计");

    // Python 7-block extraction override interop
    assert_eq!(PYTHON_EXTRACTION_PROMPT_BLOCKS.len(), 7);
    assert_eq!(resolve_extraction_block_key("system"), Some("system_role"));
    assert_eq!(
        resolve_extraction_block_key("vocab_rules_block"),
        Some("vocab_rules")
    );

    let mut settings_map = std::collections::BTreeMap::new();
    settings_map.insert(
        "turkish|chinese".to_string(),
        json!({
            "system": "CUSTOM PY SYSTEM",
            "vocab_rules_block": "CUSTOM PY VOCAB RULES"
        })
        .to_string(),
    );
    let rendered = KnowledgePromptTemplates::resolve_from_settings_map(
        &settings_map,
        "tr",
        "Chinese",
        DocumentKind::Textbook,
    );
    assert!(rendered.contains("CUSTOM PY SYSTEM"));
    assert!(rendered.contains("CUSTOM PY VOCAB RULES"));

    let exported = KnowledgePromptTemplates::default_for_pair("tr", "zh").to_python_blocks();
    assert_eq!(exported.len(), 7);
    assert!(exported.contains_key("system"));
    assert!(exported.contains_key("vocab_rules_block"));
}

#[test]
fn textbook_project_loads_legacy_python_and_rust_formats_and_converts_sections() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // 1. Legacy Python `project.json`
    let py_dir = root.join("turkish_reader_abc12345");
    std::fs::create_dir_all(&py_dir).unwrap();
    std::fs::write(
        py_dir.join("project.json"),
        serde_json::to_string_pretty(&json!({
            "version": 2,
            "project_id": "turkish_reader_abc12345",
            "name": "A Legacy Turkish Book",
            "language": "Turkish",
            "source_language": "Chinese",
            "source_path": "/books/tr.md",
            "ui_stage": 1,
            "imported_section_ids": ["sec-01"],
            "chapters": [{
                "chapter": {
                    "idx": 1,
                    "level": 2,
                    "title": "Ünite 1: Selam",
                    "slug": "unite-1-selam",
                    "markdown": "## Ünite 1: Selam\nMerhaba, nasılsınız? Çok teşekkürler."
                },
                "keep": true,
                "knowledge": {
                    "words": [
                        { "id": "ch-unite-1-selam-w001", "term": "Merhaba", "translation": "你好" },
                        { "id": "ch-unite-1-selam-w002", "term": "茶çay", "translation": "茶" }
                    ],
                    "expressions": [
                        { "id": "ch-unite-1-selam-e001", "term": "Nasılsınız?", "translation": "您好吗？" }
                    ],
                    "grammarPoints": [
                        { "id": "ch-unite-1-selam-g001", "title": "元音和谐", "explanation": "前后元音一致" }
                    ]
                },
                "error": ""
            }],
            "design": {
                "chat_history": [{ "role": "user", "content": "做一节入门课" }],
                "draft_sections": [{ "id": "sec-draft-py", "name": "Draft", "units": [] }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    // 2. Native Rust `project.json`
    let rs_proj = TextbookProject::new_blank("B Native Rust Book", "tr");
    rs_proj.save_to_dir(root).unwrap();

    let all = TextbookProject::load_all(root);
    assert_eq!(all.len(), 2);
    let py_loaded = all
        .iter()
        .find(|p| p.id == "turkish_reader_abc12345")
        .unwrap();
    assert_eq!(py_loaded.target_lang, "Turkish");
    assert_eq!(py_loaded.stage, WorkshopStage::Knowledge);
    assert_eq!(py_loaded.chapters.len(), 1);
    assert_eq!(py_loaded.knowledge.len(), 4);
    assert_eq!(py_loaded.chat_history.len(), 1);
    assert_eq!(
        py_loaded.draft_section_json.as_ref().unwrap()["id"],
        "sec-draft-py"
    );
    assert_eq!(py_loaded.imported_section_ids, vec!["sec-01".to_string()]);

    // Per-chapter extraction quality detects CJK leakage in `茶çay`!
    let eq = analyze_extraction_quality(py_loaded, None);
    assert_eq!(eq.cjk_leakage_count, 1);
    assert_eq!(eq.chapter_scores.len(), 1);
    assert_eq!(eq.chapter_scores[0].cjk_leakage_count, 1);
    assert!(eq.chapter_scores[0].cjk_leakage < 1.0);

    // TextbookPreset properties
    assert_eq!(TextbookPreset::Grammar.temperature(), 0.15);
    assert_eq!(TextbookPreset::Syllabus.window_chars(), 12000);
    assert!(TextbookPreset::Reading.is_vocab_only());
    assert!(!TextbookPreset::Syllabus.prompt_addendum().is_empty());

    // Convert chapters to deterministic, NativeCourseValidator-valid sections!
    let sections = convert_chapters_to_sections(py_loaded, "A1", "intro");
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].id, "ch-unite-1-selam-1");
    let errs = validate_section_with_native(&sections[0], "tr");
    assert!(
        errs.is_empty(),
        "converted section failed validation: {errs:?}"
    );
}

#[tokio::test]
async fn textbook_concurrent_extraction_reextract_by_quality_and_ai_classifier() {
    let (base_url, _captured) = spawn_mock_server(|_idx, body| {
        if body.contains("Classify the teaching document") {
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({"kind": "grammar", "confidence": 0.92, "reason": "verb tables"}).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        } else {
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "vocab": [{"term": "çay", "translation": "茶", "notes": "noun"}]
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        }
    })
    .await;

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);

    let prof = classify_document_with_ai(&client, &cfg, "tr", "Chinese", "Suffix table", None)
        .await
        .unwrap();
    assert_eq!(prof.kind, DocumentKind::Grammar);
    assert!(prof.reason.contains("AI："));

    let chapters = vec![
        Chapter {
            idx: 1,
            level: 2,
            title: "Ch1".to_string(),
            slug: "ch1".to_string(),
            markdown: "Bir çay lütfen.".to_string(),
        },
        Chapter {
            idx: 2,
            level: 2,
            title: "Ch2".to_string(),
            slug: "ch2".to_string(),
            markdown: "İki çay lütfen.".to_string(),
        },
    ];
    let ctx = ExtractionContext {
        target_lang: "tr",
        source_lang: "Chinese",
        doc_kind: DocumentKind::Reading,
        custom_prompt: None,
    };
    let batch = extract_chapters_concurrent(
        &client,
        &cfg,
        &chapters,
        &ctx,
        TextbookPreset::Reading,
        2,
        None,
    )
    .await;
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].0, 1);
    assert_eq!(batch[0].1.as_ref().unwrap().0[0].term, "çay");

    let re = reextract_chapter_by_quality(
        &client,
        &cfg,
        &chapters[0],
        &[],
        &["term 中混入了中文字符".to_string()],
        &ctx,
        None,
    )
    .await
    .unwrap();
    assert_eq!(re.len(), 1);
    assert_eq!(re[0].term, "çay");
}

#[test]
fn course_plan_store_loads_legacy_python_plan_and_syllabus_heuristic_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let store = CoursePlanStore::new(tmp.path());

    // Legacy Python `plan.json`
    let py_plan_dir = tmp.path().join("tr_plan_12345678");
    std::fs::create_dir_all(&py_plan_dir).unwrap();
    std::fs::write(
        py_plan_dir.join("plan.json"),
        serde_json::to_string_pretty(&json!({
            "version": 1,
            "plan_id": "tr_plan_12345678",
            "title": "土耳其语 A1-A2 整门规划",
            "description": "面向零基础学习者",
            "spec": {
                "language": "Turkish",
                "source_language": "Chinese",
                "topic": "日常土耳其语",
                "level_from": "A1",
                "level_to": "A2",
                "section_count": 2,
                "lessons_per_section": 6,
                "word_budget": 180,
                "can_do": ["能问候与自我介绍", "能在咖啡馆点单"],
                "constraints": "循序渐进"
            },
            "lexicon": [
                { "id": "w-merhaba-001", "term": "Merhaba", "translation": "你好", "pos": "interj", "section_id": "sec-01" },
                { "id": "w-cay-002", "term": "çay", "translation": "茶", "pos": "noun", "section_id": "sec-02" }
            ],
            "sections": [
                {
                    "section_id": "sec-01",
                    "name": "问候",
                    "level": "A1",
                    "unit_count": 2,
                    "lessons_per_unit": 3,
                    "template_mix": ["intro", "practice"],
                    "can_do": ["能问候", "能道谢"],
                    "brief": "寒暄场景",
                    "new_word_ids": ["w-merhaba-001"],
                    "review_terms": []
                },
                {
                    "section_id": "sec-02",
                    "name": "点单",
                    "level": "A2",
                    "unit_count": 2,
                    "lessons_per_unit": 3,
                    "template_mix": ["dialogue", "listening"],
                    "can_do": ["能点饮品"],
                    "brief": "咖啡馆点单",
                    "new_word_ids": ["w-cay-002"],
                    "review_terms": ["merhaba"]
                }
            ],
            "progress": {
                "sec-01": { "status": "imported", "usage": 500 }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let loaded = store.load("tr_plan_12345678").unwrap();
    assert_eq!(loaded.params.title, "土耳其语 A1-A2 整门规划");
    assert_eq!(loaded.params.level_from, "A1");
    assert_eq!(loaded.params.level_to, "A2");
    assert_eq!(loaded.params.new_word_budget, 180);
    assert_eq!(loaded.global_vocab.len(), 2);
    assert_eq!(loaded.sections.len(), 2);
    assert!(loaded.sections[0].generated);
    assert!(!loaded.sections[1].generated);
    assert_eq!(loaded.sections[1].review_word_ids, vec!["w-merhaba-001"]);
    assert_eq!(
        loaded.sections[1].template_mix,
        vec!["dialogue", "listening"]
    );
    assert_eq!(store.load_all().len(), 1);

    // Heuristic syllabus extraction: CEFR range, can_do, lessons_per_section, word_budget
    let syl = "土耳其语教学大纲（A1 至 B1）\n每单元 6 课时，总词汇量 600。\n- 能进行基本问候与自我介绍\n- 能在餐厅点餐与询问价格\n\nÜnite 1: Selam\n问候\n\nÜnite 2: Kafe\n点单\n\nÜnite 3: Seyahat\n旅行";
    let plan = parse_syllabus_heuristic(syl, &CoursePlanParams::default());
    assert_eq!(plan.params.level_from, "A1");
    assert_eq!(plan.params.level_to, "B1");
    assert_eq!(plan.params.lessons_per_section, 6);
    assert_eq!(plan.params.new_word_budget, 600);
    assert!(plan.params.can_do.contains("能进行基本问候"));
    assert_eq!(plan.sections.len(), 3);
    assert_eq!(plan.sections[0].level, "A1");
    assert_eq!(plan.sections[2].level, "B1");
}

#[tokio::test]
async fn ai_refine_syllabus_params_and_plan_validation_retry_loop() {
    let (base_url, captured) = spawn_mock_server(|idx, body| {
        if body.contains("Read the teaching syllabus below") {
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "topic": "伊斯坦布尔旅行实用语",
                                "level_from": "A1",
                                "level_to": "A2",
                                "section_count": 4,
                                "lessons_per_section": 5,
                                "word_budget": 160,
                                "can_do": ["能问路", "能点餐"],
                                "units": ["问候", "交通", "饮食", "购物"],
                                "constraints": "每章必含听力"
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        } else if idx == 1 {
            // Attempt 1 for course plan: deliberate CEFR level downgrade (A2 -> A1) to trigger retry!
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "global_vocab": [{"id": "w1", "term": "merhaba", "translation": "你好", "pos": "interj"}],
                                "sections": [
                                    {"title": "S1", "level": "A2", "lesson_count": 4, "new_word_ids": ["w1"], "review_word_ids": []},
                                    {"title": "S2", "level": "A1", "lesson_count": 4, "new_word_ids": [], "review_word_ids": ["w1"]}
                                ]
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        } else {
            // Attempt 2: fixed monotonic levels A1 -> A2
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "global_vocab": [{"id": "w1", "term": "merhaba", "translation": "你好", "pos": "interj"}],
                                "sections": [
                                    {"title": "S1", "level": "A1", "lesson_count": 4, "new_word_ids": ["w1"], "review_word_ids": []},
                                    {"title": "S2", "level": "A2", "lesson_count": 4, "new_word_ids": [], "review_word_ids": ["w1"]}
                                ]
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        }
    })
    .await;

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);

    let refined = ai_refine_syllabus_params(
        &client,
        &cfg,
        "大纲原文",
        &CoursePlanParams::default(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(refined.title, "伊斯坦布尔旅行实用语");
    assert_eq!(refined.section_count, 4);
    assert_eq!(refined.lessons_per_section, 5);
    assert_eq!(refined.new_word_budget, 160);

    let plan = ai_generate_course_plan_with_context(&client, &cfg, refined, "", None, None)
        .await
        .unwrap();
    assert_eq!(plan.sections[0].level, "A1");
    assert_eq!(plan.sections[1].level, "A2");
    assert!(
        plan.warnings.is_empty(),
        "expected clean plan after retry: {:?}",
        plan.warnings
    );

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[2].contains("CEFR 等级低于前一章"));
}

#[tokio::test]
async fn node_ops_grouping_hints_rewrite_normalization_and_unit_regen() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
    let s1 = bundle.sections[0].id.clone();
    let u1 = bundle.sections[0].units[0].id.clone();
    let l1 = bundle.sections[0].units[0].lessons[0].id.clone();

    let probs = vec![
        turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Error,
            path: format!("section:{s1}/unit:{u1}/lesson:{l1}"),
            message: "lesson err".to_string(),
        },
        turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Error,
            path: format!("section:{s1}/unit:{u1}"),
            message: "unit err".to_string(),
        },
        turna_course_core::Problem {
            level: turna_course_core::ProblemLevel::Warning,
            path: "vocab.json".to_string(),
            message: "global err".to_string(),
        },
    ];
    let grouped = group_problems_by_node(&bundle, &probs);
    assert_eq!(grouped.len(), 3);
    assert_eq!(grouped[0].kind, "lesson");
    assert_eq!(grouped[0].lesson_id, l1);
    assert_eq!(grouped[1].kind, "unit");
    assert_eq!(grouped[1].unit_id, u1);
    assert_eq!(grouped[2].kind, "global");

    let hint_instr = build_problem_fix_instruction(&probs[..1], Some("保持 A1 难度并用咖啡馆例句"));
    assert!(hint_instr.contains("额外用户指引"));
    assert!(hint_instr.contains("咖啡馆例句"));

    let (base_url, captured) = spawn_mock_server(move |_idx, body| {
        if body.contains("单题改写专家") {
            // Model tries to mutate id & runtimeType and uses legacy correctAnswer!
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "id": "MUTATED-ID",
                                "runtimeType": "fillBlank",
                                "prompt": "Merhaba 是什么意思？",
                                "options": ["你好", "再见", "谢谢", "早安"],
                                "correctIndex": 0,
                                "correctAnswer": "你好"
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        } else {
            // Return lesson JSON with mutated id so we verify `regenerate_unit_in_section` restores IDs!
            (
                200,
                "application/json",
                json!({
                    "choices": [{
                        "message": {
                            "content": json!({
                                "id": "WRONG-LESSON-ID",
                                "name": "Regen Lesson",
                                "template": "intro",
                                "content": {
                                    "subLessons": [{
                                        "id": "sl-r1",
                                        "name": "Sub",
                                        "stages": [{
                                            "id": "st-r1",
                                            "name": "Stage",
                                            "items": [{
                                                "id": "it-r1",
                                                "runtimeType": "multipleChoice",
                                                "prompt": "Merhaba 是什么意思？",
                                                "options": ["你好", "再见", "谢谢"],
                                                "correctIndex": 0
                                            }]
                                        }]
                                    }]
                                }
                            }).to_string()
                        }
                    }]
                })
                .to_string(),
            )
        }
    })
    .await;

    let client = AiClient::new();
    let cfg = mock_cfg(base_url);

    let orig_item = json!({
        "id": "mc-keep-id",
        "runtimeType": "multipleChoice",
        "prompt": "Old?",
        "options": ["A", "B", "C"],
        "correctIndex": 0
    });
    let rewritten = ai_rewrite_item(&client, &cfg, &orig_item, "换个题干", "tr", None)
        .await
        .unwrap();
    assert_eq!(rewritten["id"], "mc-keep-id");
    assert_eq!(rewritten["runtimeType"], "multipleChoice");
    assert!(rewritten.get("correctAnswer").is_none());

    let orig_sec = &bundle.sections[0];
    let orig_lesson_ids: Vec<String> = orig_sec.units[0]
        .lessons
        .iter()
        .map(|l| l.id.clone())
        .collect();
    let regen_sec =
        regenerate_unit_in_section(&client, &cfg, orig_sec, &u1, "提高例句地道性", "tr", None)
            .await
            .unwrap();
    let regen_lesson_ids: Vec<String> = regen_sec.units[0]
        .lessons
        .iter()
        .map(|l| l.id.clone())
        .collect();
    assert_eq!(regen_lesson_ids, orig_lesson_ids);

    // Fix specific lesson with custom hint
    let fixed_sec = ai_fix_node_problems_with_hint(
        &client,
        &cfg,
        orig_sec,
        Some(&u1),
        Some(&l1),
        &probs[..1],
        Some("使用咖啡馆场景"),
        "tr",
        None,
    )
    .await
    .unwrap();
    assert_eq!(fixed_sec.units[0].lessons[0].id, l1);

    let reqs = captured.lock().unwrap();
    assert!(reqs.iter().any(|r| r.contains("教学法与质量约束")));
    assert!(reqs.iter().any(|r| r.contains("使用咖啡馆场景")));
}

#[tokio::test]
async fn batch4_strict_schema_pricing_delete_plan_streaming_and_prompt_contract() {
    // 1. Strict JSON Schema with additionalProperties: false and closed required list
    let schema = section_json_schema();
    assert_eq!(schema["strict"], true);
    assert_eq!(schema["schema"]["additionalProperties"], false);
    let req_arr = schema["schema"]["required"].as_array().unwrap();
    assert!(req_arr.iter().any(|v| v == "level"));
    assert!(req_arr.iter().any(|v| v == "prerequisiteSectionIds"));

    // 2. Auto-reasoning triggers `high` on DeepSeek host + unknown models yield None cost
    let ds_auto = AiConfig {
        provider_id: "custom".to_string(),
        base_url: "https://api.deepseek.com/v1".to_string(),
        api_key: "sk-test".to_string(),
        model_chat: "deepseek-chat".to_string(),
        model_json: "deepseek-chat".to_string(),
        reasoning: false,
        ..Default::default()
    };
    let mut ds_payload = json!({ "model": "deepseek-chat" });
    apply_reasoning_payload(&mut ds_payload, &ds_auto, "deepseek-chat");
    assert_eq!(ds_payload["reasoning_effort"], "high");

    assert_eq!(estimate_cost("unknown-custom-model", 10_000, 10_000), None);
    let tracker = UsageTracker::new_in_memory();
    tracker.record("unknown-custom-model", 1000, 1000);
    assert_eq!(tracker.snapshot().estimated_cost_usd, 0.0);
    assert_eq!(tracker.snapshot().estimated_cost_cny, 0.0);

    // 3. Template + 17 interaction schema prompt block covers all key rules
    let contract = template_and_interaction_schema_block("dialogue", "tr", "Chinese");
    assert!(contract.contains("ankiHtmlCard"));
    assert!(contract.contains("dialogueScene"));
    assert!(contract.contains("imageRecall"));

    // 4. CoursePlanStore::delete_plan blocks path traversal outside store_root
    let tmp = tempfile::tempdir().unwrap();
    let victim = tmp.path().join("victim");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("keep.txt"), "safe").unwrap();
    let root = tmp.path().join("plans");
    std::fs::create_dir_all(&root).unwrap();
    let store = CoursePlanStore::new(&root);
    assert!(store.delete_plan("../victim").is_err());
    assert!(store.delete_plan("").is_err());
    assert!(victim.join("keep.txt").exists());

    // 5. Python 7-block key interop in KnowledgePromptTemplates
    let py_blocks = json!({
        "system": "PY_SYS",
        "vocab_rules_block": "PY_VOCAB",
        "intro": "PY_EXPR",
        "rules_block": "PY_GRAMMAR",
        "schema_block": "PY_DLG",
        "vocab_intro": "PY_READ",
        "vocab_schema_block": "PY_SYL"
    });
    let tpl = KnowledgePromptTemplates::from_json_compat(&py_blocks, "tr", "Chinese");
    assert_eq!(tpl.system_role, "PY_SYS");
    assert_eq!(
        tpl.to_python_blocks()
            .get("rules_block")
            .map(String::as_str),
        Some("PY_GRAMMAR")
    );

    // 6. extract_chapters_concurrent_with_progress streams completion events
    let (base_url, _) = spawn_mock_server(|_req_idx, _req_body| {
        (
            200,
            "application/json",
            json!({
                "choices": [{ "message": { "content": r#"{"vocab":[{"term":"ev","translation":"家","notes":""}],"expressions":[],"grammar":[]}"# } }]
            })
            .to_string(),
        )
    })
    .await;
    let client = AiClient::new();
    let cfg = mock_cfg(base_url);
    let chs = vec![
        Chapter {
            idx: 1,
            title: "Ch1".to_string(),
            markdown: "ev".to_string(),
            level: 1,
            slug: "ch1".to_string(),
        },
        Chapter {
            idx: 2,
            title: "Ch2".to_string(),
            markdown: "su".to_string(),
            level: 1,
            slug: "ch2".to_string(),
        },
    ];
    let ectx = ExtractionContext {
        target_lang: "tr",
        source_lang: "Chinese",
        doc_kind: DocumentKind::Textbook,
        custom_prompt: None,
    };
    let (ptx, prx) = std::sync::mpsc::channel();
    let res = extract_chapters_concurrent_with_progress(
        &client,
        &cfg,
        &chs,
        &ectx,
        TextbookPreset::General,
        2,
        None,
        Some(ptx),
    )
    .await;
    assert_eq!(res.len(), 2);
    let streamed: Vec<_> = prx.try_iter().collect();
    assert_eq!(streamed.len(), 2);
}
