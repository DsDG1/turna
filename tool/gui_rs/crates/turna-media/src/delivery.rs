//! Finalization delivery check: same-ID content diff, media manifest hard gate,
//! and Markdown release report export.
//!
//! Mirrors `tool/gui/src/backend/course_delivery.py` & `manifest_service.py`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::CourseBundle;

const IMAGE_STR_KEYS: &[&str] = &["imageAsset"];
const IMAGE_LIST_KEYS: &[&str] = &["imageAssets", "frontImageAssets", "backImageAssets"];
const AUDIO_STR_KEYS: &[&str] = &["audioAsset"];
const AUDIO_LIST_KEYS: &[&str] = &["audioAssets", "frontAudioAssets", "backAudioAssets"];

pub const FINAL_MEDIA_STATUSES: &[&str] = &["approved", "existing-asset"];
pub const FINAL_AUDIO_STATUSES: &[&str] = &["approved"];

#[derive(Debug, Clone, Default)]
pub struct CourseMediaRefs {
    pub images: BTreeSet<String>,
    pub audios: BTreeSet<String>,
}

/// Scan `sections`, `vocab`, and `expressions` for all referenced image & audio assets.
pub fn collect_course_media_references(bundle: &CourseBundle) -> CourseMediaRefs {
    let mut refs = CourseMediaRefs::default();
    if let Ok(v) = serde_json::to_value(&bundle.sections) {
        walk_media(&v, &mut refs);
    }
    if let Ok(v) = serde_json::to_value(&bundle.vocab) {
        walk_media(&v, &mut refs);
    }
    if let Ok(v) = serde_json::to_value(&bundle.expressions) {
        walk_media(&v, &mut refs);
    }
    refs
}

fn record_ref(raw: &str, target: &mut BTreeSet<String>) {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty()
        || s.starts_with("anki://")
        || s.starts_with("turnapack://")
        || s.starts_with("http://")
        || s.starts_with("https://")
    {
        return;
    }
    target.insert(s);
}

fn walk_media(val: &Value, refs: &mut CourseMediaRefs) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if IMAGE_STR_KEYS.contains(&k.as_str()) {
                    if let Some(s) = v.as_str() {
                        record_ref(s, &mut refs.images);
                    }
                } else if IMAGE_LIST_KEYS.contains(&k.as_str()) {
                    if let Some(arr) = v.as_array() {
                        for item in arr.iter().filter_map(Value::as_str) {
                            record_ref(item, &mut refs.images);
                        }
                    }
                } else if AUDIO_STR_KEYS.contains(&k.as_str()) {
                    if let Some(s) = v.as_str() {
                        record_ref(s, &mut refs.audios);
                    }
                } else if AUDIO_LIST_KEYS.contains(&k.as_str()) {
                    if let Some(arr) = v.as_array() {
                        for item in arr.iter().filter_map(Value::as_str) {
                            record_ref(item, &mut refs.audios);
                        }
                    }
                } else {
                    walk_media(v, refs);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                walk_media(item, refs);
            }
        }
        _ => {}
    }
}

/// Map language code to `assets/sounds/<lang_dir>` folder name (`tr` -> `turkish`).
pub fn sounds_lang_dir(language_code: &str) -> String {
    match language_code.trim().to_lowercase().as_str() {
        "tr" | "turkish" => "turkish".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "turkish".to_string(),
    }
}

/// Resolve an image or audio asset path on disk relative to course_dir / workspace / repo root.
pub fn resolve_asset_on_disk(
    course_dir: &Path,
    language_code: &str,
    asset_ref: &str,
    is_audio: bool,
) -> Option<PathBuf> {
    let ref_norm = asset_ref.trim().replace('\\', "/");
    if ref_norm.is_empty() || ref_norm.contains("://") {
        return None;
    }

    let rel_path = if is_audio && !ref_norm.contains('/') {
        let stem = ref_norm.strip_suffix(".mp3").unwrap_or(&ref_norm);
        format!("assets/sounds/{}/listening/{stem}.mp3", sounds_lang_dir(language_code))
    } else {
        ref_norm
    };

    let mut candidates = vec![course_dir.join(&rel_path)];
    if let Some(parent) = course_dir.parent() {
        candidates.push(parent.join(&rel_path));
    }
    for anc in course_dir.ancestors() {
        if anc.join("pubspec.yaml").is_file() || anc.join("assets").is_dir() {
            candidates.push(anc.join(&rel_path));
            break;
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaGateIssue {
    pub asset: String,
    pub kind: String,   // "image" | "audio"
    pub reason: String, // "missing_file" | "unregistered" | "not_approved"
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct MediaGateReport {
    pub total_images: usize,
    pub total_audios: usize,
    pub blocking_issues: Vec<MediaGateIssue>,
    pub unused_manifest_entries: Vec<String>,
}

impl MediaGateReport {
    pub fn passed(&self) -> bool {
        self.blocking_issues.is_empty()
    }
}

fn load_manifest_statuses(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return map;
    };
    let entries = val
        .get("entries")
        .or_else(|| val.get("items"))
        .or_else(|| val.get("assets"));
    if let Some(arr) = entries.and_then(Value::as_array) {
        for item in arr {
            let asset = item
                .get("asset")
                .or_else(|| item.get("path"))
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .replace('\\', "/");
            let status = item
                .get("reviewStatus")
                .or_else(|| item.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .trim()
                .to_lowercase();
            if !asset.is_empty() {
                map.insert(asset, status);
            }
        }
    } else if let Some(obj) = entries.and_then(Value::as_object) {
        for (k, v) in obj {
            let status = v
                .get("reviewStatus")
                .or_else(|| v.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .trim()
                .to_lowercase();
            map.insert(k.replace('\\', "/"), status);
        }
    }
    map
}

/// Enforce the finalization media hard gate against `media_manifest.json` & `audio_manifest.json`.
pub fn audit_delivery_media_gate(bundle: &CourseBundle, course_dir: &Path) -> MediaGateReport {
    let refs = collect_course_media_references(bundle);
    let media_statuses = load_manifest_statuses(&course_dir.join("media_manifest.json"));
    let audio_statuses = load_manifest_statuses(&course_dir.join("audio_manifest.json"));

    let mut report = MediaGateReport {
        total_images: refs.images.len(),
        total_audios: refs.audios.len(),
        blocking_issues: Vec::new(),
        unused_manifest_entries: Vec::new(),
    };

    for img in &refs.images {
        if resolve_asset_on_disk(course_dir, &bundle.index.language, img, false).is_none() {
            report.blocking_issues.push(MediaGateIssue {
                asset: img.clone(),
                kind: "image".to_string(),
                reason: "missing_file".to_string(),
                status: String::new(),
                detail: "图片文件不存在于课程目录或仓库 assets 中".to_string(),
            });
            continue;
        }
        match media_statuses.get(img) {
            None => report.blocking_issues.push(MediaGateIssue {
                asset: img.clone(),
                kind: "image".to_string(),
                reason: "unregistered".to_string(),
                status: "unregistered".to_string(),
                detail: "未登记在 media_manifest.json".to_string(),
            }),
            Some(st) if !FINAL_MEDIA_STATUSES.contains(&st.as_str()) => {
                report.blocking_issues.push(MediaGateIssue {
                    asset: img.clone(),
                    kind: "image".to_string(),
                    reason: "not_approved".to_string(),
                    status: st.clone(),
                    detail: format!("当前状态 `{st}`，定稿要求 approved 或 existing-asset"),
                });
            }
            _ => {}
        }
    }

    for aud in &refs.audios {
        if resolve_asset_on_disk(course_dir, &bundle.index.language, aud, true).is_none() {
            report.blocking_issues.push(MediaGateIssue {
                asset: aud.clone(),
                kind: "audio".to_string(),
                reason: "missing_file".to_string(),
                status: String::new(),
                detail: "音频文件不存在于课程目录或 assets/sounds 中".to_string(),
            });
            continue;
        }
        match audio_statuses.get(aud) {
            None => report.blocking_issues.push(MediaGateIssue {
                asset: aud.clone(),
                kind: "audio".to_string(),
                reason: "unregistered".to_string(),
                status: "unregistered".to_string(),
                detail: "未登记在 audio_manifest.json".to_string(),
            }),
            Some(st) if !FINAL_AUDIO_STATUSES.contains(&st.as_str()) => {
                report.blocking_issues.push(MediaGateIssue {
                    asset: aud.clone(),
                    kind: "audio".to_string(),
                    reason: "not_approved".to_string(),
                    status: st.clone(),
                    detail: format!("当前状态 `{st}`，定稿要求 approved"),
                });
            }
            _ => {}
        }
    }

    for key in media_statuses.keys() {
        if !refs.images.contains(key) {
            report.unused_manifest_entries.push(format!("image:{key}"));
        }
    }
    for key in audio_statuses.keys() {
        if !refs.audios.contains(key) {
            report.unused_manifest_entries.push(format!("audio:{key}"));
        }
    }

    report
}

#[derive(Debug, Clone, Default)]
pub struct ContentDiffSummary {
    pub added_lessons: Vec<String>,
    pub removed_lessons: Vec<String>,
    pub changed_lessons: Vec<String>,
    pub unchanged_lessons: usize,
    pub vocab_added: usize,
    pub vocab_removed: usize,
    pub vocab_changed: usize,
}

/// Compare two course bundles by immutable ID (e.g. on-disk baseline vs current working copy).
pub fn compute_content_diff(baseline: &CourseBundle, current: &CourseBundle) -> ContentDiffSummary {
    let mut base_lessons: BTreeMap<String, Value> = BTreeMap::new();
    for s in &baseline.sections {
        for u in &s.units {
            for l in &u.lessons {
                if let Ok(v) = serde_json::to_value(l) {
                    base_lessons.insert(l.id.clone(), v);
                }
            }
        }
    }
    let mut cur_lessons: BTreeMap<String, Value> = BTreeMap::new();
    for s in &current.sections {
        for u in &s.units {
            for l in &u.lessons {
                if let Ok(v) = serde_json::to_value(l) {
                    cur_lessons.insert(l.id.clone(), v);
                }
            }
        }
    }

    let mut diff = ContentDiffSummary::default();
    for (id, cur_v) in &cur_lessons {
        match base_lessons.get(id) {
            None => diff.added_lessons.push(id.clone()),
            Some(base_v) if base_v != cur_v => diff.changed_lessons.push(id.clone()),
            Some(_) => diff.unchanged_lessons += 1,
        }
    }
    for id in base_lessons.keys() {
        if !cur_lessons.contains_key(id) {
            diff.removed_lessons.push(id.clone());
        }
    }

    let base_v: HashMap<&str, Value> = baseline
        .vocab
        .iter()
        .filter_map(|w| serde_json::to_value(w).ok().map(|v| (w.id.as_str(), v)))
        .collect();
    let cur_v: HashMap<&str, Value> = current
        .vocab
        .iter()
        .filter_map(|w| serde_json::to_value(w).ok().map(|v| (w.id.as_str(), v)))
        .collect();
    for (id, v) in &cur_v {
        match base_v.get(id) {
            None => diff.vocab_added += 1,
            Some(bv) if bv != v => diff.vocab_changed += 1,
            _ => {}
        }
    }
    for id in base_v.keys() {
        if !cur_v.contains_key(id) {
            diff.vocab_removed += 1;
        }
    }

    diff
}

/// Render a Markdown finalization & delivery report.
pub fn render_delivery_report_md(
    language: &str,
    diff: &ContentDiffSummary,
    media: &MediaGateReport,
) -> String {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let gate_str = if media.passed() {
        "✅ 通过（可定稿 / 交给 App）"
    } else {
        "❌ 阻断（存在缺失或未审校媒体）"
    };
    let mut md = format!(
        "# Turna 课程定稿检查报告 ({language})\n\n\
         - 生成时间：{ts}\n\
         - 媒体硬门状态：**{gate_str}**\n\
         - 引用媒体：图片 {} 个，音频 {} 个\n\n\
         ## 1. 同 ID 内容 Diff\n\n\
         - 新增课时：{}\n\
         - 删除课时：{}\n\
         - 正文变更课时：{}\n\
         - 未变化课时：{}\n\
         - 词汇变更：+{} / -{} / ~{}\n\n\
         ## 2. 媒体硬门明细\n\n",
        media.total_images,
        media.total_audios,
        diff.added_lessons.len(),
        diff.removed_lessons.len(),
        diff.changed_lessons.len(),
        diff.unchanged_lessons,
        diff.vocab_added,
        diff.vocab_removed,
        diff.vocab_changed,
    );
    if media.blocking_issues.is_empty() {
        md.push_str("- 所有当前引用媒体均存在且已审校通过。\n");
    } else {
        for iss in &media.blocking_issues {
            md.push_str(&format!(
                "- **[{} / {}]** `{}` — {}\n",
                iss.kind, iss.reason, iss.asset, iss.detail
            ));
        }
    }
    if !media.unused_manifest_entries.is_empty() {
        md.push_str(&format!(
            "\n### 未使用的旧清单条目 ({} 条，仅提醒不阻断)\n\n",
            media.unused_manifest_entries.len()
        ));
        for u in media.unused_manifest_entries.iter().take(20) {
            md.push_str(&format!("- `{u}`\n"));
        }
    }
    md
}
