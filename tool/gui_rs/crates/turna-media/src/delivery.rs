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
    pub sections_changed: usize,
    pub units_changed: usize,
    pub added_lessons: Vec<String>,
    pub removed_lessons: Vec<String>,
    pub changed_lessons: Vec<String>,
    pub unchanged_lessons: usize,
    pub vocab_added: usize,
    pub vocab_removed: usize,
    pub vocab_changed: usize,
    pub expressions_added: usize,
    pub expressions_removed: usize,
    pub expressions_changed: usize,
    pub grammar_added: usize,
    pub grammar_removed: usize,
    pub grammar_changed: usize,
}

/// Compare two course bundles by immutable ID across all 6 scopes:
/// sections, units, lessons, vocab, expressions, grammar_points.
pub fn compute_content_diff(baseline: &CourseBundle, current: &CourseBundle) -> ContentDiffSummary {
    let mut diff = ContentDiffSummary::default();

    let base_secs: HashMap<&str, Value> = baseline
        .sections
        .iter()
        .filter_map(|s| serde_json::to_value(s).ok().map(|v| (s.id.as_str(), v)))
        .collect();
    for s in &current.sections {
        if let Ok(v) = serde_json::to_value(s) {
            if base_secs.get(s.id.as_str()) != Some(&v) {
                diff.sections_changed += 1;
            }
        }
    }

    let base_units: HashMap<&str, Value> = baseline
        .sections
        .iter()
        .flat_map(|s| s.units.iter())
        .filter_map(|u| serde_json::to_value(u).ok().map(|v| (u.id.as_str(), v)))
        .collect();
    for s in &current.sections {
        for u in &s.units {
            if let Ok(v) = serde_json::to_value(u) {
                if base_units.get(u.id.as_str()) != Some(&v) {
                    diff.units_changed += 1;
                }
            }
        }
    }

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

    let count_map_diff = |base: &HashMap<&str, Value>, cur: &HashMap<&str, Value>| -> (usize, usize, usize) {
        let (mut add, mut rem, mut chg) = (0, 0, 0);
        for (id, v) in cur {
            match base.get(id) {
                None => add += 1,
                Some(bv) if bv != v => chg += 1,
                _ => {}
            }
        }
        for id in base.keys() {
            if !cur.contains_key(id) {
                rem += 1;
            }
        }
        (add, rem, chg)
    };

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
    (diff.vocab_added, diff.vocab_removed, diff.vocab_changed) = count_map_diff(&base_v, &cur_v);

    let base_e: HashMap<&str, Value> = baseline
        .expressions
        .iter()
        .filter_map(|e| serde_json::to_value(e).ok().map(|v| (e.id.as_str(), v)))
        .collect();
    let cur_e: HashMap<&str, Value> = current
        .expressions
        .iter()
        .filter_map(|e| serde_json::to_value(e).ok().map(|v| (e.id.as_str(), v)))
        .collect();
    (diff.expressions_added, diff.expressions_removed, diff.expressions_changed) =
        count_map_diff(&base_e, &cur_e);

    let base_g: HashMap<&str, Value> = baseline
        .grammar_points
        .iter()
        .filter_map(|g| serde_json::to_value(g).ok().map(|v| (g.id.as_str(), v)))
        .collect();
    let cur_g: HashMap<&str, Value> = current
        .grammar_points
        .iter()
        .filter_map(|g| serde_json::to_value(g).ok().map(|v| (g.id.as_str(), v)))
        .collect();
    (diff.grammar_added, diff.grammar_removed, diff.grammar_changed) =
        count_map_diff(&base_g, &cur_g);

    diff
}

// ---------------------------------------------------------------------------
// Manifest Read / Write & Missing Asset Registration (mirrors manifest_service.py)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaManifestEntry {
    pub asset: String,
    #[serde(default)]
    pub alt: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub generated_by: String,
    #[serde(default = "default_pending_status")]
    pub review_status: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioManifestEntry {
    pub asset: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub speakers: String,
    #[serde(default = "default_speed")]
    pub speed: f32,
    #[serde(default = "default_pending_status")]
    pub review_status: String,
}

fn default_pending_status() -> String {
    "pending".to_string()
}

fn default_speed() -> f32 {
    0.9
}

pub fn load_media_manifest_entries(course_dir: &Path) -> Vec<MediaManifestEntry> {
    let path = course_dir.join("media_manifest.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    if let Some(entries) = val.get("entries").and_then(Value::as_array) {
        entries
            .iter()
            .filter_map(|e| serde_json::from_value::<MediaManifestEntry>(e.clone()).ok())
            .collect()
    } else if let Some(obj) = val.as_object() {
        obj.iter()
            .filter_map(|(k, v)| {
                let o = v.as_object()?;
                Some(MediaManifestEntry {
                    asset: k.clone(),
                    alt: o.get("alt").and_then(Value::as_str).unwrap_or("").to_string(),
                    source: o.get("source").and_then(Value::as_str).unwrap_or("").to_string(),
                    generated_by: o
                        .get("generatedBy")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    review_status: o
                        .get("reviewStatus")
                        .and_then(Value::as_str)
                        .unwrap_or("pending")
                        .to_string(),
                })
            })
            .collect()
    } else {
        Vec::new()
    }
}

pub fn save_media_manifest_entries(
    course_dir: &Path,
    entries: &[MediaManifestEntry],
) -> Result<(), String> {
    let path = course_dir.join("media_manifest.json");
    let doc = serde_json::json!({ "entries": entries });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("写入 media_manifest.json 失败: {e}"))
}

pub fn load_audio_manifest_entries(course_dir: &Path) -> Vec<AudioManifestEntry> {
    let path = course_dir.join("audio_manifest.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    if let Some(entries) = val.get("entries").and_then(Value::as_array) {
        entries
            .iter()
            .filter_map(|e| serde_json::from_value::<AudioManifestEntry>(e.clone()).ok())
            .collect()
    } else if let Some(obj) = val.as_object() {
        obj.iter()
            .filter_map(|(k, v)| {
                let o = v.as_object()?;
                Some(AudioManifestEntry {
                    asset: k.clone(),
                    text: o.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                    speakers: o
                        .get("speakers")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    speed: o.get("speed").and_then(Value::as_f64).unwrap_or(0.9) as f32,
                    review_status: o
                        .get("reviewStatus")
                        .and_then(Value::as_str)
                        .unwrap_or("pending")
                        .to_string(),
                })
            })
            .collect()
    } else {
        Vec::new()
    }
}

pub fn save_audio_manifest_entries(
    course_dir: &Path,
    entries: &[AudioManifestEntry],
) -> Result<(), String> {
    let path = course_dir.join("audio_manifest.json");
    let doc = serde_json::json!({ "entries": entries });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("写入 audio_manifest.json 失败: {e}"))
}

/// Register any referenced images/audios not yet listed in media_manifest.json / audio_manifest.json.
/// Returns `(added_images, added_audios)`.
pub fn register_missing_media_entries(
    bundle: &CourseBundle,
    course_dir: &Path,
) -> Result<(usize, usize), String> {
    let refs = collect_course_media_references(bundle);
    let mut media_entries = load_media_manifest_entries(course_dir);
    let mut audio_entries = load_audio_manifest_entries(course_dir);

    let mut added_img = 0usize;
    for img in &refs.images {
        if !media_entries.iter().any(|e| e.asset == *img) {
            media_entries.push(MediaManifestEntry {
                asset: img.clone(),
                alt: String::new(),
                source: "course-author".to_string(),
                generated_by: String::new(),
                review_status: "pending".to_string(),
            });
            added_img += 1;
        }
    }
    let mut added_aud = 0usize;
    for aud in &refs.audios {
        if !audio_entries.iter().any(|e| e.asset == *aud) {
            audio_entries.push(AudioManifestEntry {
                asset: aud.clone(),
                text: String::new(),
                speakers: String::new(),
                speed: 0.9,
                review_status: "pending".to_string(),
            });
            added_aud += 1;
        }
    }

    if added_img > 0 {
        save_media_manifest_entries(course_dir, &media_entries)?;
    }
    if added_aud > 0 {
        save_audio_manifest_entries(course_dir, &audio_entries)?;
    }
    Ok((added_img, added_aud))
}

// ---------------------------------------------------------------------------
// Finalization Version Bump & App Handoff (Builtin registration + .turnapack)
// ---------------------------------------------------------------------------

pub fn bump_semver_patch(ver: &str) -> String {
    let trimmed = ver.trim();
    if trimmed.is_empty() {
        return "1.0.1".to_string();
    }
    let mut parts: Vec<u64> = trimmed
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect();
    while parts.len() < 3 {
        parts.push(0);
    }
    if let Some(last) = parts.last_mut() {
        *last += 1;
    }
    parts
        .into_iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(".")
}

/// Confirm finalization: optionally bump `index.version` (and expressions version when vocab/expressions changed),
/// validate + save atomically, and roll back version bump on validation failure.
pub fn finalize_course_with_bump(
    store: &mut turna_course_core::CourseStore,
    validator: &dyn turna_course_core::CourseValidator,
    bump_index_version: bool,
) -> turna_course_core::SaveResult {
    let prev_index_ver = store.bundle.index.version;
    if bump_index_version {
        store.bundle.index.version = store.bundle.index.version.saturating_add(1);
    }
    let res = store.save_with_validator(validator);
    if !res.ok && bump_index_version {
        store.bundle.index.version = prev_index_ver;
    }
    res
}

/// Register a repository-local course as a builtin course in `assets/courses/manifest.json`.
pub fn deliver_builtin_course(
    course_dir: &Path,
    language_code: &str,
    display_name: &str,
) -> Result<String, String> {
    let repo_root = course_dir
        .ancestors()
        .find(|a| a.join("pubspec.yaml").is_file() || a.join("assets").is_dir())
        .ok_or_else(|| "未检测到 Flutter 仓库根目录（缺少 pubspec.yaml / assets/）".to_string())?;

    let rel_dir = course_dir
        .strip_prefix(repo_root)
        .map_err(|_| "课程目录不在当前仓库内，请改用「导出 .turnapack」".to_string())?
        .to_string_lossy()
        .replace('\\', "/");

    let manifest_path = repo_root.join("assets/courses/manifest.json");
    let mut doc: Value = if manifest_path.is_file() {
        let raw = fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({ "courses": [] }))
    } else {
        serde_json::json!({ "courses": [] })
    };

    let courses = doc
        .as_object_mut()
        .ok_or("manifest.json 格式无效")?
        .entry("courses".to_string())
        .or_insert_with(|| serde_json::json!([]));
    let arr = courses.as_array_mut().ok_or("manifest.json courses 须为数组")?;

    let course_id = course_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(language_code)
        .to_string();
    let entry = serde_json::json!({
        "id": course_id,
        "language": language_code,
        "name": display_name,
        "path": rel_dir,
        "updatedAt": Local::now().to_rfc3339()
    });
    if let Some(existing) = arr
        .iter_mut()
        .find(|c| c.get("id").and_then(Value::as_str) == Some(course_id.as_str()))
    {
        *existing = entry;
    } else {
        arr.push(entry);
    }

    if let Some(parent) = manifest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("写入 assets/courses/manifest.json 失败: {e}"))?;

    Ok(format!("已登记内置课 `{course_id}` 至 {}", manifest_path.display()))
}

/// Export a standalone `.turnapack` zip package with course JSONs, media files, and pack manifest.
pub fn deliver_turnapack(
    bundle: &CourseBundle,
    course_dir: &Path,
    out_zip_path: &Path,
    license: &str,
) -> Result<String, String> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    if let Some(parent) = out_zip_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file = fs::File::create(out_zip_path)
        .map_err(|e| format!("创建 .turnapack 文件失败: {e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    // Pack manifest
    let lang = bundle.index.language.trim();
    let pack_manifest = serde_json::json!({
        "format": "turnapack/v1",
        "language": lang,
        "idPrefix": format!("ll-{lang}-"),
        "version": bundle.index.version,
        "license": if license.trim().is_empty() { "CC-BY-SA-4.0" } else { license.trim() },
        "exportedAt": Local::now().to_rfc3339()
    });
    zip.start_file("pack_manifest.json", opts)
        .map_err(|e| e.to_string())?;
    zip.write_all(
        serde_json::to_string_pretty(&pack_manifest)
            .unwrap_or_default()
            .as_bytes(),
    )
    .map_err(|e| e.to_string())?;

    // Write course JSONs into temp dir and pack
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    turna_course_core::write_files_to_dir(bundle, tmp.path()).map_err(|e| e.to_string())?;

    fn add_dir_recursive(
        zip: &mut zip::ZipWriter<fs::File>,
        base: &Path,
        dir: &Path,
        prefix: &str,
        opts: SimpleFileOptions,
    ) -> Result<usize, String> {
        let mut count = 0usize;
        if !dir.is_dir() {
            return Ok(0);
        }
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if path.is_dir() {
                count += add_dir_recursive(zip, base, &path, prefix, opts)?;
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                let zip_name = if prefix.is_empty() {
                    rel
                } else {
                    format!("{prefix}/{rel}")
                };
                zip.start_file(zip_name, opts).map_err(|e| e.to_string())?;
                let bytes = fs::read(&path).map_err(|e| e.to_string())?;
                zip.write_all(&bytes).map_err(|e| e.to_string())?;
                count += 1;
            }
        }
        Ok(count)
    }

    let mut total_files = add_dir_recursive(&mut zip, tmp.path(), tmp.path(), "", opts)?;
    let media_dir = course_dir.join("media");
    if media_dir.is_dir() {
        total_files += add_dir_recursive(&mut zip, course_dir, &media_dir, "", opts)?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(format!(
        "已导出 .turnapack（含 {total_files} 个文件）：{}",
        out_zip_path.display()
    ))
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
