pub mod delivery;
pub mod preview;
pub mod tts;

pub use delivery::{
    audit_delivery_media_gate, bump_semver_patch, collect_course_media_references,
    compute_content_diff, deliver_builtin_course, deliver_turnapack, finalize_course_with_bump,
    load_audio_manifest_entries, load_media_manifest_entries, register_missing_media_entries,
    render_delivery_report_md, resolve_asset_on_disk, save_audio_manifest_entries,
    save_media_manifest_entries, sounds_lang_dir, AudioManifestEntry, ContentDiffSummary,
    CourseMediaRefs, MediaGateIssue, MediaGateReport, MediaManifestEntry,
};
pub use preview::{
    append_preview_feedback, export_course_preview_site, load_preview_feedback,
    mark_feedback_handled, publish_preview_via_scp, render_section_preview_html,
    render_section_preview_html_ext, save_preview_feedback, start_local_preview_server,
    LocalPreviewServerHandle, PreviewFeedbackItem,
};
pub use tts::{
    collect_listening_tts_targets, decode_audio_hex_or_base64, decode_hex, derive_language_boost,
    synthesize_minimax_mp3, ListeningAudioTask, TtsError, TtsRequestConfig, SUPPORTED_MODELS,
    TTS_EMOTIONS, TTS_LANGUAGE_BOOSTS, TTS_VOICE_CHOICES,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use turna_course_core::{init_new_course, NewCourseConfig};

    #[test]
    fn media_hard_gate_blocks_pending_and_passes_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        // Attach an audioAsset to section1-u1-l1
        bundle.sections[0].units[0].lessons[0].content.insert(
            "listeningPhases".to_string(),
            json!([{
                "id": "lp-1",
                "type": "dialogue",
                "audioAsset": "greet-01",
                "transcript": "Merhaba!",
                "items": []
            }]),
        );

        // Missing file -> blocked
        let rep1 = audit_delivery_media_gate(&bundle, tmp.path());
        assert!(!rep1.passed());
        assert_eq!(rep1.blocking_issues[0].reason, "missing_file");

        // Create file at assets/sounds/turkish/listening/greet-01.mp3, but pending in manifest -> still blocked
        let mp3_path = tmp.path().join("assets/sounds/turkish/listening/greet-01.mp3");
        fs::create_dir_all(mp3_path.parent().unwrap()).unwrap();
        fs::write(&mp3_path, b"ID3dummy").unwrap();
        fs::write(
            tmp.path().join("audio_manifest.json"),
            r#"{"entries":[{"asset":"greet-01","reviewStatus":"generated"}]}"#,
        )
        .unwrap();
        let rep2 = audit_delivery_media_gate(&bundle, tmp.path());
        assert!(!rep2.passed());
        assert_eq!(rep2.blocking_issues[0].reason, "not_approved");

        // Mark approved -> passes!
        fs::write(
            tmp.path().join("audio_manifest.json"),
            r#"{"entries":[{"asset":"greet-01","reviewStatus":"approved"}]}"#,
        )
        .unwrap();
        let rep3 = audit_delivery_media_gate(&bundle, tmp.path());
        assert!(rep3.passed(), "expected gate pass, got {:?}", rep3.blocking_issues);
    }

    #[test]
    fn tts_language_boost_and_hex_decoder() {
        assert_eq!(derive_language_boost("tr", ""), "Turkish");
        assert_eq!(derive_language_boost("tr", "English"), "English");
        assert_eq!(derive_language_boost("xx", ""), "auto");
        assert_eq!(decode_hex("48656c6c6f").unwrap(), b"Hello");
    }

    #[test]
    fn content_diff_and_static_preview_export() {
        let tmp = tempfile::tempdir().unwrap();
        let base = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();
        let mut cur = base.clone();
        cur.sections[0].units[0].lessons[0].name = "Renamed".to_string();
        let diff = compute_content_diff(&base, &cur);
        assert_eq!(diff.changed_lessons.len(), 1);

        let out_dir = tmp.path().join("preview_site");
        let idx = export_course_preview_site(&cur, &out_dir).unwrap();
        assert!(idx.is_file());
        let html = fs::read_to_string(out_dir.join("section1.html")).unwrap();
        assert!(html.contains("Renamed"));
    }

    #[test]
    fn manifest_rw_turnapack_and_base64_tts_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = init_new_course(tmp.path(), &NewCourseConfig::default()).unwrap();

        // Base64 fallback decoder
        let decoded = decode_audio_hex_or_base64("SGVsbG8=").unwrap();
        assert_eq!(decoded, b"Hello");

        // Manifest RW roundtrip
        let entries = vec![MediaManifestEntry {
            asset: "media/images/a.png".to_string(),
            alt: "test".to_string(),
            source: "author".to_string(),
            generated_by: String::new(),
            review_status: "approved".to_string(),
        }];
        save_media_manifest_entries(tmp.path(), &entries).unwrap();
        let loaded = load_media_manifest_entries(tmp.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].review_status, "approved");

        // .turnapack export
        let pack_path = tmp.path().join("out.turnapack");
        let msg = deliver_turnapack(&bundle, tmp.path(), &pack_path, "CC-BY-SA-4.0").unwrap();
        assert!(msg.contains("turnapack"));
        assert!(pack_path.is_file());
    }
}
