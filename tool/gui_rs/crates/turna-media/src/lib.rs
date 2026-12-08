pub mod delivery;
pub mod preview;
pub mod tts;

pub use delivery::{
    audit_delivery_media_gate, collect_course_media_references, compute_content_diff,
    render_delivery_report_md, resolve_asset_on_disk, sounds_lang_dir, ContentDiffSummary,
    CourseMediaRefs, MediaGateIssue, MediaGateReport,
};
pub use preview::{
    export_course_preview_site, publish_preview_via_scp, render_section_preview_html,
};
pub use tts::{
    collect_listening_tts_targets, decode_hex, derive_language_boost, synthesize_minimax_mp3,
    ListeningAudioTask, TtsError, TtsRequestConfig, SUPPORTED_MODELS,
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
}
