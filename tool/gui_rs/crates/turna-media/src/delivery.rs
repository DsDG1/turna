//! Finalization delivery check, lossless media/audio manifest R/W, built-in course
//! registration (`assets/courses/manifest.json` + `pubspec.yaml`), and `.turnapack` v1/v2 export.
//!
//! Mirrors `retired-python-gui/src/backend/course_delivery.py` & `manifest_service.py`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use turna_course_core::{
    find_workspace_or_repo_root, is_internal_media_uri, language_sound_dir,
    project_section_shells, resolve_course_asset_path, write_json_atomic, CourseAssetResolver,
    CourseBundle, ExpressionEntry, GrammarPoint, Lesson, Section, Unit, VocabEntry,
    ALLOWED_AUDIO_EXTENSIONS, ALLOWED_IMAGE_EXTENSIONS,
};

const IMAGE_STR_KEYS: &[&str] = &["imageAsset"];
const IMAGE_LIST_KEYS: &[&str] = &["imageAssets", "frontImageAssets", "backImageAssets"];
const AUDIO_STR_KEYS: &[&str] = &["audioAsset"];
const AUDIO_LIST_KEYS: &[&str] = &["audioAssets", "frontAudioAssets", "backAudioAssets"];

const REFERENCE_STRING_KEYS: &[&str] = &[
    "wordId",
    "expressionId",
    "grammarPointId",
    "introducedInLessonId",
    "nextLessonId",
    "nextSubLessonId",
    "interactionId",
    "speakerId",
    "categoryId",
];

const REFERENCE_LIST_KEYS: &[&str] = &[
    "prerequisiteSectionIds",
    "prerequisiteUnitIds",
    "prerequisiteLessonIds",
    "linkedGrammarPointIds",
    "linkedWordIds",
    "linkedExpressionIds",
    "exampleExpressionIds",
    "exampleSentenceIds",
    "targetExpressionIds",
    "targetGrammarPointIds",
];

const MEDIA_STRING_KEYS: &[&str] = &["audioAsset", "imageAsset"];
const MEDIA_LIST_KEYS: &[&str] = &[
    "audioAssets",
    "imageAssets",
    "frontAudioAssets",
    "frontImageAssets",
    "backAudioAssets",
    "backImageAssets",
];

const ALWAYS_RESERVED_CODES: &[&str] = &["tr", "fr", "anki"];
const DEFAULT_LICENSE_NAME: &str = "All rights reserved";
const MAX_TURNAPACK_V1_BYTES: usize = 20 * 1024 * 1024;
const MAX_TURNAPACK_V2_BYTES: u64 = 80 * 1024 * 1024;

pub const FINAL_MEDIA_STATUSES: &[&str] = &["approved", "existing-asset"];
pub const FINAL_AUDIO_STATUSES: &[&str] = &["approved"];

pub const MEDIA_REVIEW_STATUSES: &[&str] = &[
    "pending",
    "generated",
    "rendered-locally",
    "approved",
    "existing-asset",
    "needs-revision",
];

pub const AUDIO_REVIEW_STATUSES: &[&str] = &["pending", "generated", "approved", "needs-revision"];

#[derive(Debug, Clone, Default)]
pub struct CourseMediaRefs {
    pub images: BTreeSet<String>,
    pub audios: BTreeSet<String>,
    /// Bare vocab/expression IDs handled by word-level TTS (excluded from listening audio gate).
    pub tts_ids: BTreeSet<String>,
}

/// Scan `sections`, `vocab`, `expressions`, and `grammar_points` for referenced image & audio assets.
/// Word/expression IDs used as TTS references are recorded in `tts_ids` and excluded from `audios`.
pub fn collect_course_media_references(bundle: &CourseBundle) -> CourseMediaRefs {
    let mut refs = CourseMediaRefs::default();
    for w in &bundle.vocab {
        let id = w.id.trim();
        if !id.is_empty() {
            refs.tts_ids.insert(id.to_string());
        }
        walk_media_btree(&w.extra, &mut refs);
    }
    for e in &bundle.expressions {
        let id = e.id.trim();
        if !id.is_empty() {
            refs.tts_ids.insert(id.to_string());
        }
        walk_media_btree(&e.extra, &mut refs);
    }
    for g in &bundle.grammar_points {
        for item in &g.practice_items {
            walk_media(item, &mut refs);
        }
        walk_media_btree(&g.extra, &mut refs);
    }
    for sec in &bundle.sections {
        walk_media_btree(&sec.extra, &mut refs);
        for unit in &sec.units {
            walk_media_btree(&unit.extra, &mut refs);
            for lesson in &unit.lessons {
                walk_media_map(&lesson.content, &mut refs);
                walk_media_btree(&lesson.extra, &mut refs);
            }
        }
    }

    // Filter out bare word/expression TTS IDs from audited audio references
    let tts_ids = &refs.tts_ids;
    refs.audios.retain(|aud| {
        if aud.contains('/') {
            return true;
        }
        let stem = aud.strip_suffix(".mp3").unwrap_or(aud);
        !tts_ids.contains(aud) && !tts_ids.contains(stem)
    });

    refs
}

fn record_ref(raw: &str, target: &mut BTreeSet<String>) {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty()
        || is_internal_media_uri(&s)
        || s.starts_with("http://")
        || s.starts_with("https://")
    {
        return;
    }
    target.insert(s);
}

fn walk_media_kv(k: &str, v: &Value, refs: &mut CourseMediaRefs) {
    if IMAGE_STR_KEYS.contains(&k) {
        if let Some(s) = v.as_str() {
            record_ref(s, &mut refs.images);
        }
    } else if IMAGE_LIST_KEYS.contains(&k) {
        if let Some(arr) = v.as_array() {
            for item in arr.iter().filter_map(Value::as_str) {
                record_ref(item, &mut refs.images);
            }
        }
    } else if AUDIO_STR_KEYS.contains(&k) {
        if let Some(s) = v.as_str() {
            record_ref(s, &mut refs.audios);
        }
    } else if AUDIO_LIST_KEYS.contains(&k) {
        if let Some(arr) = v.as_array() {
            for item in arr.iter().filter_map(Value::as_str) {
                record_ref(item, &mut refs.audios);
            }
        }
    } else {
        walk_media(v, refs);
    }
}

fn walk_media_map(map: &Map<String, Value>, refs: &mut CourseMediaRefs) {
    for (k, v) in map {
        walk_media_kv(k.as_str(), v, refs);
    }
}

fn walk_media_btree(map: &BTreeMap<String, Value>, refs: &mut CourseMediaRefs) {
    for (k, v) in map {
        walk_media_kv(k.as_str(), v, refs);
    }
}

fn walk_media(val: &Value, refs: &mut CourseMediaRefs) {
    match val {
        Value::Object(map) => walk_media_map(map, refs),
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
    language_sound_dir(language_code)
}

/// Resolve an image or audio asset path on disk via the unified core resolver.
pub fn resolve_asset_on_disk(
    course_dir: &Path,
    language_code: &str,
    asset_ref: &str,
    _is_audio: bool,
) -> Option<PathBuf> {
    resolve_course_asset_path(course_dir, language_code, asset_ref)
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

fn load_manifest_statuses(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return map;
    };
    let entries = val
        .get("assets")
        .or_else(|| val.get("entries"))
        .or_else(|| val.get("items"));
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
    } else if let Some(obj) = entries
        .and_then(Value::as_object)
        .or_else(|| val.as_object())
    {
        for (k, v) in obj {
            let Some(item) = v.as_object() else {
                continue;
            };
            let status = item
                .get("reviewStatus")
                .or_else(|| item.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .trim()
                .to_lowercase();
            map.insert(k.trim().replace('\\', "/"), status);
        }
    }
    map
}

/// Enforce the finalization media hard gate against `media_manifest.json` & `audio_manifest.json`.
/// Reports `missing_file` and manifest registration/approval issues independently (never masking one with another).
pub fn audit_delivery_media_gate(bundle: &CourseBundle, course_dir: &Path) -> MediaGateReport {
    let refs = collect_course_media_references(bundle);
    let media_statuses = load_manifest_statuses(&course_dir.join("media_manifest.json"));
    let audio_statuses = load_manifest_statuses(&course_dir.join("audio_manifest.json"));
    let mut resolver = CourseAssetResolver::new(course_dir, &bundle.index.language);

    let mut report = MediaGateReport {
        total_images: refs.images.len(),
        total_audios: refs.audios.len(),
        blocking_issues: Vec::new(),
        unused_manifest_entries: Vec::new(),
    };

    for img in &refs.images {
        if resolver.resolve(img).is_none() {
            report.blocking_issues.push(MediaGateIssue {
                asset: img.clone(),
                kind: "image".to_string(),
                reason: "missing_file".to_string(),
                status: String::new(),
                detail: "图片文件不存在于课程目录或仓库 assets 中".to_string(),
            });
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
        if resolver.resolve(aud).is_none() {
            report.blocking_issues.push(MediaGateIssue {
                asset: aud.clone(),
                kind: "audio".to_string(),
                reason: "missing_file".to_string(),
                status: String::new(),
                detail: "音频文件不存在于课程目录或 assets/sounds 中".to_string(),
            });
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

// ---------------------------------------------------------------------------
// Full 6-Scope Content Diff
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ContentDiffSummary {
    pub sections_added: usize,
    pub sections_removed: usize,
    pub sections_changed: usize,
    pub sections_unchanged: usize,
    pub units_added: usize,
    pub units_removed: usize,
    pub units_changed: usize,
    pub units_unchanged: usize,
    pub added_lessons: Vec<String>,
    pub removed_lessons: Vec<String>,
    pub changed_lessons: Vec<String>,
    pub unchanged_lessons: usize,
    pub vocab_added: usize,
    pub vocab_removed: usize,
    pub vocab_changed: usize,
    pub vocab_unchanged: usize,
    pub expressions_added: usize,
    pub expressions_removed: usize,
    pub expressions_changed: usize,
    pub expressions_unchanged: usize,
    pub grammar_added: usize,
    pub grammar_removed: usize,
    pub grammar_changed: usize,
    pub grammar_unchanged: usize,
}

impl ContentDiffSummary {
    pub fn vocab_or_expressions_changed(&self) -> bool {
        self.vocab_added > 0
            || self.vocab_removed > 0
            || self.vocab_changed > 0
            || self.expressions_added > 0
            || self.expressions_removed > 0
            || self.expressions_changed > 0
    }
}

fn count_map_diff<T: PartialEq>(
    base: &HashMap<&str, &T>,
    cur: &HashMap<&str, &T>,
) -> (usize, usize, usize, usize) {
    let (mut add, mut rem, mut chg, mut unchg) = (0, 0, 0, 0);
    for (id, v) in cur {
        match base.get(id) {
            None => add += 1,
            Some(bv) if *bv != *v => chg += 1,
            Some(_) => unchg += 1,
        }
    }
    for id in base.keys() {
        if !cur.contains_key(id) {
            rem += 1;
        }
    }
    (add, rem, chg, unchg)
}

/// Compare two course bundles by immutable ID across all 6 scopes symmetrically:
/// sections, units, lessons, vocab, expressions, grammar_points.
pub fn compute_content_diff(baseline: &CourseBundle, current: &CourseBundle) -> ContentDiffSummary {
    let mut diff = ContentDiffSummary::default();

    let base_secs: HashMap<&str, &Section> = baseline
        .sections
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    let cur_secs: HashMap<&str, &Section> = current
        .sections
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    (
        diff.sections_added,
        diff.sections_removed,
        diff.sections_changed,
        diff.sections_unchanged,
    ) = count_map_diff(&base_secs, &cur_secs);

    let base_units: HashMap<&str, &Unit> = baseline
        .sections
        .iter()
        .flat_map(|s| s.units.iter())
        .map(|u| (u.id.as_str(), u))
        .collect();
    let cur_units: HashMap<&str, &Unit> = current
        .sections
        .iter()
        .flat_map(|s| s.units.iter())
        .map(|u| (u.id.as_str(), u))
        .collect();
    (
        diff.units_added,
        diff.units_removed,
        diff.units_changed,
        diff.units_unchanged,
    ) = count_map_diff(&base_units, &cur_units);

    let mut base_lessons: BTreeMap<&str, &Lesson> = BTreeMap::new();
    for s in &baseline.sections {
        for u in &s.units {
            for l in &u.lessons {
                base_lessons.insert(l.id.as_str(), l);
            }
        }
    }
    let mut cur_lessons: BTreeMap<&str, &Lesson> = BTreeMap::new();
    for s in &current.sections {
        for u in &s.units {
            for l in &u.lessons {
                cur_lessons.insert(l.id.as_str(), l);
            }
        }
    }

    for (&id, &cur_l) in &cur_lessons {
        match base_lessons.get(id) {
            None => diff.added_lessons.push(id.to_string()),
            Some(&base_l) if base_l != cur_l => diff.changed_lessons.push(id.to_string()),
            Some(_) => diff.unchanged_lessons += 1,
        }
    }
    for &id in base_lessons.keys() {
        if !cur_lessons.contains_key(id) {
            diff.removed_lessons.push(id.to_string());
        }
    }

    let base_v: HashMap<&str, &VocabEntry> = baseline
        .vocab
        .iter()
        .map(|w| (w.id.as_str(), w))
        .collect();
    let cur_v: HashMap<&str, &VocabEntry> = current
        .vocab
        .iter()
        .map(|w| (w.id.as_str(), w))
        .collect();
    (
        diff.vocab_added,
        diff.vocab_removed,
        diff.vocab_changed,
        diff.vocab_unchanged,
    ) = count_map_diff(&base_v, &cur_v);

    let base_e: HashMap<&str, &ExpressionEntry> = baseline
        .expressions
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();
    let cur_e: HashMap<&str, &ExpressionEntry> = current
        .expressions
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();
    (
        diff.expressions_added,
        diff.expressions_removed,
        diff.expressions_changed,
        diff.expressions_unchanged,
    ) = count_map_diff(&base_e, &cur_e);

    let base_g: HashMap<&str, &GrammarPoint> = baseline
        .grammar_points
        .iter()
        .map(|g| (g.id.as_str(), g))
        .collect();
    let cur_g: HashMap<&str, &GrammarPoint> = current
        .grammar_points
        .iter()
        .map(|g| (g.id.as_str(), g))
        .collect();
    (
        diff.grammar_added,
        diff.grammar_removed,
        diff.grammar_changed,
        diff.grammar_unchanged,
    ) = count_map_diff(&base_g, &cur_g);

    diff
}

// ---------------------------------------------------------------------------
// Lossless Manifest Read / Write & Missing Asset Registration
// ---------------------------------------------------------------------------

fn deserialize_speakers<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    match val {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(arr)) => Ok(arr
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect()),
        Some(Value::String(s)) => Ok(s
            .split([',', '，', ';', '、'])
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect()),
        _ => Ok(Vec::new()),
    }
}

fn default_pending_status() -> String {
    "pending".to_string()
}

fn default_image_kind() -> String {
    "image".to_string()
}

fn default_speed() -> f32 {
    0.9
}

fn default_manifest_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaManifestEntry {
    pub asset: String,
    #[serde(default = "default_image_kind")]
    pub kind: String,
    #[serde(default)]
    pub alt: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub generated_by: String,
    #[serde(default = "default_pending_status")]
    pub review_status: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl MediaManifestEntry {
    pub fn new(asset: impl Into<String>) -> Self {
        Self {
            asset: asset.into(),
            kind: "image".to_string(),
            alt: String::new(),
            source: "author-added".to_string(),
            generated_by: "manual".to_string(),
            review_status: "pending".to_string(),
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaManifestDoc {
    #[serde(default = "default_manifest_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ota: Option<String>,
    #[serde(default)]
    pub assets: Vec<MediaManifestEntry>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for MediaManifestDoc {
    fn default() -> Self {
        Self {
            version: 1,
            ota: Some("json-only; media requires an app release".to_string()),
            assets: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl MediaManifestDoc {
    /// Register missing image references from pre-collected `refs` in-memory.
    pub fn register_missing_from_refs(&mut self, refs: &CourseMediaRefs) -> usize {
        let mut existing: BTreeSet<String> = self
            .assets
            .iter()
            .map(|e| e.asset.trim().replace('\\', "/"))
            .collect();
        let mut added = 0usize;
        for img in &refs.images {
            if existing.insert(img.clone()) {
                self.assets.push(MediaManifestEntry::new(img.clone()));
                added += 1;
            }
        }
        added
    }

    /// Register missing image references from `bundle` in-memory without writing to disk.
    /// Newly added entries use `source = "author-added"`, `generated_by = "manual"`,
    /// `review_status = "pending"` (matching `manifest_service.py:225-249`).
    /// Returns the number of entries added.
    pub fn register_missing_in_memory(&mut self, bundle: &CourseBundle) -> usize {
        let refs = collect_course_media_references(bundle);
        self.register_missing_from_refs(&refs)
    }

    /// Alias of [`MediaManifestDoc::register_missing_in_memory`].
    pub fn register_missing_references(&mut self, bundle: &CourseBundle) -> usize {
        self.register_missing_in_memory(bundle)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioManifestEntry {
    pub asset: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lesson_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default, deserialize_with = "deserialize_speakers")]
    pub speakers: Vec<String>,
    #[serde(default)]
    pub voice_id: Option<String>,
    #[serde(default = "default_speed")]
    pub speed: f32,
    #[serde(default = "default_pending_status")]
    pub review_status: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl AudioManifestEntry {
    pub fn new(asset: impl Into<String>) -> Self {
        Self {
            asset: asset.into(),
            lesson_id: None,
            text: String::new(),
            speakers: Vec::new(),
            voice_id: None,
            speed: 0.9,
            review_status: "pending".to_string(),
            extra: BTreeMap::new(),
        }
    }

    pub fn speakers_display(&self) -> String {
        self.speakers.join(", ")
    }

    pub fn set_speakers_from_str(&mut self, raw: &str) {
        self.speakers = raw
            .split([',', '，', ';', '、'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioManifestDoc {
    #[serde(default = "default_manifest_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub assets: Vec<AudioManifestEntry>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for AudioManifestDoc {
    fn default() -> Self {
        Self {
            version: 1,
            status: Some("pending-generation-and-human-review".to_string()),
            provider: Some("MiniMax".to_string()),
            model: Some("configured-by-tool/generate_audio.py".to_string()),
            assets: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl AudioManifestDoc {
    /// Register missing non-TTS audio references from pre-collected `refs` in-memory.
    pub fn register_missing_from_refs(&mut self, refs: &CourseMediaRefs) -> usize {
        let mut existing: BTreeSet<String> = self
            .assets
            .iter()
            .map(|e| e.asset.trim().replace('\\', "/"))
            .collect();
        let mut added = 0usize;
        for aud in &refs.audios {
            if existing.insert(aud.clone()) {
                self.assets.push(AudioManifestEntry::new(aud.clone()));
                added += 1;
            }
        }
        added
    }

    /// Register missing non-TTS audio references from `bundle` in-memory without writing to disk.
    /// Returns the number of entries added.
    pub fn register_missing_in_memory(&mut self, bundle: &CourseBundle) -> usize {
        let refs = collect_course_media_references(bundle);
        self.register_missing_from_refs(&refs)
    }
}

pub fn load_media_manifest_doc(course_dir: &Path) -> MediaManifestDoc {
    let path = course_dir.join("media_manifest.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return MediaManifestDoc::default();
    };
    let Ok(mut val) = serde_json::from_str::<Value>(&raw) else {
        return MediaManifestDoc::default();
    };
    if let Some(obj) = val.as_object_mut() {
        // Normalize legacy "entries" or "items" array into canonical "assets"
        if !obj.contains_key("assets") {
            if let Some(legacy) = obj.remove("entries").or_else(|| obj.remove("items")) {
                obj.insert("assets".to_string(), legacy);
            } else if obj.values().all(Value::is_object) && !obj.is_empty() {
                // Legacy dict keyed by asset path
                let mut assets = Vec::new();
                for (k, v) in obj.iter() {
                    if let Some(mut item) = v.as_object().cloned() {
                        item.entry("asset".to_string())
                            .or_insert_with(|| Value::String(k.clone()));
                        if let Ok(entry) =
                            serde_json::from_value::<MediaManifestEntry>(Value::Object(item))
                        {
                            assets.push(entry);
                        }
                    }
                }
                return MediaManifestDoc {
                    assets,
                    ..Default::default()
                };
            }
        }
    }
    serde_json::from_value::<MediaManifestDoc>(val).unwrap_or_default()
}

pub fn save_media_manifest_doc(course_dir: &Path, doc: &MediaManifestDoc) -> Result<(), String> {
    let path = course_dir.join("media_manifest.json");
    write_json_atomic(&path, doc).map_err(|e| format!("写入 media_manifest.json 失败: {e}"))
}

pub fn load_media_manifest_entries(course_dir: &Path) -> Vec<MediaManifestEntry> {
    load_media_manifest_doc(course_dir).assets
}

pub fn save_media_manifest_entries(
    course_dir: &Path,
    entries: &[MediaManifestEntry],
) -> Result<(), String> {
    let mut doc = load_media_manifest_doc(course_dir);
    doc.assets = entries.to_vec();
    save_media_manifest_doc(course_dir, &doc)
}

pub fn load_audio_manifest_doc(course_dir: &Path) -> AudioManifestDoc {
    let path = course_dir.join("audio_manifest.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return AudioManifestDoc::default();
    };
    let Ok(mut val) = serde_json::from_str::<Value>(&raw) else {
        return AudioManifestDoc::default();
    };
    if let Some(obj) = val.as_object_mut() {
        if !obj.contains_key("assets") {
            if let Some(legacy) = obj.remove("entries").or_else(|| obj.remove("items")) {
                obj.insert("assets".to_string(), legacy);
            } else if obj.values().all(Value::is_object) && !obj.is_empty() {
                let mut assets = Vec::new();
                for (k, v) in obj.iter() {
                    if let Some(mut item) = v.as_object().cloned() {
                        item.entry("asset".to_string())
                            .or_insert_with(|| Value::String(k.clone()));
                        if let Ok(entry) =
                            serde_json::from_value::<AudioManifestEntry>(Value::Object(item))
                        {
                            assets.push(entry);
                        }
                    }
                }
                return AudioManifestDoc {
                    assets,
                    ..Default::default()
                };
            }
        }
    }
    serde_json::from_value::<AudioManifestDoc>(val).unwrap_or_default()
}

pub fn save_audio_manifest_doc(course_dir: &Path, doc: &AudioManifestDoc) -> Result<(), String> {
    let path = course_dir.join("audio_manifest.json");
    if doc.assets.is_empty() && !path.is_file() {
        return Ok(());
    }
    write_json_atomic(&path, doc).map_err(|e| format!("写入 audio_manifest.json 失败: {e}"))
}

/// Save both `media_manifest.json` and `audio_manifest.json` atomically.
/// Skips creating an empty `audio_manifest.json` if `audio_doc.assets.is_empty()` and
/// the file did not previously exist (matching Python `manifest_dialog.py`).
pub fn save_manifests(
    course_dir: &Path,
    media_doc: &MediaManifestDoc,
    audio_doc: &AudioManifestDoc,
) -> Result<(), String> {
    save_media_manifest_doc(course_dir, media_doc)?;
    save_audio_manifest_doc(course_dir, audio_doc)?;
    Ok(())
}

pub fn load_audio_manifest_entries(course_dir: &Path) -> Vec<AudioManifestEntry> {
    load_audio_manifest_doc(course_dir).assets
}

pub fn save_audio_manifest_entries(
    course_dir: &Path,
    entries: &[AudioManifestEntry],
) -> Result<(), String> {
    let mut doc = load_audio_manifest_doc(course_dir);
    doc.assets = entries.to_vec();
    save_audio_manifest_doc(course_dir, &doc)
}

/// Register any referenced images/audios not yet listed in `media_manifest.json` / `audio_manifest.json`.
/// Returns `(added_images, added_audios)`.
pub fn register_missing_media_entries(
    bundle: &CourseBundle,
    course_dir: &Path,
) -> Result<(usize, usize), String> {
    let mut media_doc = load_media_manifest_doc(course_dir);
    let mut audio_doc = load_audio_manifest_doc(course_dir);

    let refs = collect_course_media_references(bundle);
    let added_img = media_doc.register_missing_from_refs(&refs);
    let added_aud = audio_doc.register_missing_from_refs(&refs);

    if added_img > 0 {
        save_media_manifest_doc(course_dir, &media_doc)?;
    }
    if added_aud > 0 {
        save_audio_manifest_doc(course_dir, &audio_doc)?;
    }
    Ok((added_img, added_aud))
}

// ---------------------------------------------------------------------------
// Finalization Version Bump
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FinalizeDeliveryOptions {
    /// Whether to bump `index.version` (and `expressions_version` when vocab/expressions changed).
    /// Defaults to `false` so finalization never mutates version numbers unless explicitly requested.
    pub bump_version: bool,
}

/// Finalize and atomically save the course according to `options`.
/// When `options.bump_version == false`, neither `index.version` nor `expressions_version`
/// (nor `index.extra["expressionsVersion"]`) is touched.
pub fn finalize_course_delivery(
    store: &mut turna_course_core::CourseStore,
    validator: &dyn turna_course_core::CourseValidator,
    options: &FinalizeDeliveryOptions,
) -> turna_course_core::SaveResult {
    finalize_course_with_bump(store, validator, options.bump_version)
}

/// Confirm finalization: optionally bump `index.version` (and `expressions_version` when vocab
/// or expressions changed relative to disk), validate + save atomically, and roll back on failure.
pub fn finalize_course_with_bump(
    store: &mut turna_course_core::CourseStore,
    validator: &dyn turna_course_core::CourseValidator,
    bump_index_version: bool,
) -> turna_course_core::SaveResult {
    let prev_index_ver = store.bundle.index.version;
    let prev_expr_ver = store.bundle.expressions_version;
    let prev_index_expr_ver = store.bundle.index.extra.get("expressionsVersion").cloned();

    let mut bumped_expr = false;
    if bump_index_version {
        store.bundle.index.version = store.bundle.index.version.saturating_add(1);
        if let Some(dir) = &store.course_dir {
            if let Ok(baseline) = turna_course_core::load_course(dir) {
                let diff = compute_content_diff(&baseline, &store.bundle);
                if diff.vocab_or_expressions_changed() {
                    store.bundle.expressions_version =
                        store.bundle.expressions_version.saturating_add(1);
                    if let Some(ev) = store.bundle.index.extra.get("expressionsVersion").cloned() {
                        let next_val = match ev {
                            Value::String(s) => Value::String(bump_semver_patch(&s)),
                            Value::Number(n) => {
                                Value::from(n.as_u64().unwrap_or(1).saturating_add(1))
                            }
                            other => other,
                        };
                        store
                            .bundle
                            .index
                            .extra
                            .insert("expressionsVersion".to_string(), next_val);
                    }
                    bumped_expr = true;
                }
            }
        }
    }

    let res = store.save_with_validator(validator);
    if !res.ok && bump_index_version {
        store.bundle.index.version = prev_index_ver;
        if bumped_expr {
            store.bundle.expressions_version = prev_expr_ver;
            match prev_index_expr_ver {
                Some(v) => {
                    store
                        .bundle
                        .index
                        .extra
                        .insert("expressionsVersion".to_string(), v);
                }
                None => {
                    store.bundle.index.extra.remove("expressionsVersion");
                }
            }
        }
    }
    res
}

// ---------------------------------------------------------------------------
// Language Profile, Builtin Registration (`manifest.json` + `pubspec.yaml`),
// and `.turnapack` v1 / v2 Export (mirrors `course_delivery.py`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageProfile {
    pub code: String,
    pub display_name: String,
    pub tts_locale: String,
    pub native_label: String,
    pub signature_chars: String,
    pub license_name: String,
    pub license_attribution: String,
    pub license_link: String,
}

pub fn is_valid_language_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    (2..=3).contains(&bytes.len()) && bytes.iter().all(|b| b.is_ascii_lowercase())
}

fn first_nonempty(vals: &[Option<&str>]) -> String {
    for s in vals.iter().flatten() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    String::new()
}

fn default_tts_locale(code: &str) -> String {
    if code.len() == 2 {
        format!("{code}-{}", code.to_ascii_uppercase())
    } else {
        code.to_string()
    }
}

pub fn resolve_language_profile(
    index: &Map<String, Value>,
    manifest_entry: Option<&Map<String, Value>>,
    display_name_override: Option<&str>,
    license_name_override: Option<&str>,
) -> Result<LanguageProfile, String> {
    let code = index
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !is_valid_language_code(&code) {
        return Err(format!("语言代码必须匹配 ^[a-z]{{2,3}}$（当前：{code:?}）"));
    }
    let m = |k: &str| manifest_entry.and_then(|e| e.get(k)).and_then(Value::as_str);
    let idx = |k: &str| index.get(k).and_then(Value::as_str);

    let display_name = first_nonempty(&[
        display_name_override,
        idx("displayName"),
        m("displayName"),
        Some(code.as_str()),
    ]);
    let default_tts = default_tts_locale(&code);
    let tts_locale = first_nonempty(&[idx("ttsLocale"), m("ttsLocale"), Some(default_tts.as_str())]);
    let native_label = first_nonempty(&[
        idx("nativeLabel"),
        m("nativeLabel"),
        Some(display_name.as_str()),
    ]);
    let signature_chars = first_nonempty(&[idx("signatureChars"), m("signatureChars")]);

    let license_obj = index.get("license").and_then(Value::as_object);
    let license_name = first_nonempty(&[
        license_name_override,
        license_obj.and_then(|l| l.get("name")).and_then(Value::as_str),
        Some(DEFAULT_LICENSE_NAME),
    ]);
    let license_attribution = license_obj
        .and_then(|l| l.get("attribution"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let license_link = license_obj
        .and_then(|l| l.get("link"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    Ok(LanguageProfile {
        code,
        display_name,
        tts_locale,
        native_label,
        signature_chars,
        license_name,
        license_attribution,
        license_link,
    })
}

pub fn apply_language_profile(index: &mut Map<String, Value>, profile: &LanguageProfile) {
    index.insert(
        "displayName".to_string(),
        Value::String(profile.display_name.clone()),
    );
    index.insert(
        "ttsLocale".to_string(),
        Value::String(profile.tts_locale.clone()),
    );
    index.insert(
        "nativeLabel".to_string(),
        Value::String(profile.native_label.clone()),
    );
    if !profile.signature_chars.is_empty() {
        index.insert(
            "signatureChars".to_string(),
            Value::String(profile.signature_chars.clone()),
        );
    }
    index.insert(
        "license".to_string(),
        json!({
            "name": profile.license_name,
            "attribution": profile.license_attribution,
            "link": profile.license_link,
        }),
    );
}

/// Directory name when `course_dir` is strictly `<repo_root>/assets/courses/<dir>`.
pub fn repo_course_dir_name(course_dir: &Path, repo_root: &Path) -> Option<String> {
    let courses = repo_root.join("assets").join("courses");
    let courses_canon = courses.canonicalize().unwrap_or(courses);
    let course_canon = course_dir.canonicalize().unwrap_or_else(|_| course_dir.to_path_buf());
    let rel = course_canon.strip_prefix(&courses_canon).ok()?;
    let mut comps = rel.components();
    let first = comps.next()?;
    if comps.next().is_some() {
        return None;
    }
    let name = first.as_os_str().to_str()?;
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some(name.to_string())
}

/// Reserved built-in language codes (`tr`, `fr`, `anki` + `assets/courses/manifest.json` codes).
pub fn builtin_codes(repo_root: Option<&Path>) -> Result<BTreeSet<String>, String> {
    let mut codes: BTreeSet<String> = ALWAYS_RESERVED_CODES.iter().map(|s| (*s).to_string()).collect();
    let Some(root) = repo_root else {
        return Ok(codes);
    };
    let manifest = root.join("assets").join("courses").join("manifest.json");
    if !manifest.is_file() {
        return Ok(codes);
    }
    let raw = fs::read_to_string(&manifest)
        .map_err(|e| format!("无法读取 manifest.json：{e}"))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("无法解析 manifest.json：{e}"))?;
    if let Some(arr) = val.get("languages").and_then(Value::as_array) {
        for item in arr {
            if let Some(code) = item.get("code").and_then(Value::as_str) {
                let c = code.trim();
                if !c.is_empty() {
                    codes.insert(c.to_string());
                }
            }
        }
    }
    Ok(codes)
}

fn find_manifest_entry(repo_root: &Path, code: &str) -> Option<Map<String, Value>> {
    let manifest = repo_root.join("assets").join("courses").join("manifest.json");
    let raw = fs::read_to_string(&manifest).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("languages")?
        .as_array()?
        .iter()
        .find_map(|item| {
            let obj = item.as_object()?;
            if obj.get("code").and_then(Value::as_str) == Some(code) {
                Some(obj.clone())
            } else {
                None
            }
        })
}

/// Upsert a language descriptor row in `manifest.json`'s canonical `"languages"` array.
/// Never overwrites `dir` for an existing code.
pub fn upsert_manifest_language(
    doc: &mut Value,
    profile: &LanguageProfile,
    dir_name: &str,
) -> Result<(), String> {
    let obj = doc
        .as_object_mut()
        .ok_or_else(|| "manifest.json 必须是对象".to_string())?;
    let languages = obj
        .entry("languages".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let arr = languages
        .as_array_mut()
        .ok_or_else(|| "manifest.json 的 languages 必须是数组".to_string())?;

    for item in arr.iter_mut() {
        if let Some(row) = item.as_object_mut() {
            if row.get("code").and_then(Value::as_str) == Some(profile.code.as_str()) {
                row.insert(
                    "displayName".to_string(),
                    Value::String(profile.display_name.clone()),
                );
                row.insert(
                    "ttsLocale".to_string(),
                    Value::String(profile.tts_locale.clone()),
                );
                if !profile.native_label.is_empty() {
                    row.insert(
                        "nativeLabel".to_string(),
                        Value::String(profile.native_label.clone()),
                    );
                }
                if !profile.signature_chars.is_empty() {
                    row.insert(
                        "signatureChars".to_string(),
                        Value::String(profile.signature_chars.clone()),
                    );
                }
                return Ok(());
            }
        }
    }

    let mut entry = Map::new();
    entry.insert("code".to_string(), Value::String(profile.code.clone()));
    entry.insert(
        "displayName".to_string(),
        Value::String(profile.display_name.clone()),
    );
    entry.insert(
        "ttsLocale".to_string(),
        Value::String(profile.tts_locale.clone()),
    );
    entry.insert("dir".to_string(), Value::String(dir_name.to_string()));
    entry.insert(
        "nativeLabel".to_string(),
        Value::String(profile.native_label.clone()),
    );
    if !profile.signature_chars.is_empty() {
        entry.insert(
            "signatureChars".to_string(),
            Value::String(profile.signature_chars.clone()),
        );
    }
    arr.push(Value::Object(entry));
    Ok(())
}

/// Idempotently ensure the three Flutter asset directory lines exist in `pubspec.yaml`.
pub fn insert_course_asset_lines(text: &str, dir_name: &str) -> Result<String, String> {
    if dir_name.is_empty()
        || dir_name.contains('/')
        || dir_name.contains('\\')
        || dir_name.starts_with('.')
    {
        return Err(format!("课程目录名无效：{dir_name:?}"));
    }
    let wanted = [
        format!("assets/courses/{dir_name}/"),
        format!("assets/courses/{dir_name}/sections/"),
        format!("assets/courses/{dir_name}/media/"),
    ];
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(ToString::to_string).collect();
    let stripped: Vec<String> = lines.iter().map(|l| l.trim().to_string()).collect();
    let wanted_stripped: BTreeSet<String> = wanted.iter().map(|w| format!("- {w}")).collect();
    let existing_set: BTreeSet<&str> = stripped.iter().map(String::as_str).collect();

    if wanted_stripped
        .iter()
        .all(|w| existing_set.contains(w.as_str()))
    {
        if text.ends_with('\n') || text.is_empty() {
            return Ok(text.to_string());
        }
        return Ok(format!("{text}{newline}"));
    }

    let mut indent = "    ".to_string();
    for line in &lines {
        if line.trim().starts_with("- assets/") {
            let trimmed_start = line.trim_start_matches([' ', '\t']);
            indent = line[..line.len() - trimmed_start.len()].to_string();
            break;
        }
    }

    let existing_at: Vec<usize> = stripped
        .iter()
        .enumerate()
        .filter_map(|(i, s)| wanted_stripped.contains(s).then_some(i))
        .collect();

    let anchor = if !existing_at.is_empty() {
        let mut a = existing_at[0];
        for &idx in existing_at.iter().rev() {
            lines.remove(idx);
            if idx < a {
                a -= 1;
            }
        }
        a
    } else {
        let mut found = None;
        for (i, s) in stripped.iter().enumerate() {
            if s.starts_with("- assets/courses/") {
                found = Some(i + 1);
            }
        }
        if found.is_none() {
            for (i, s) in stripped.iter().enumerate() {
                if s == "assets:" {
                    found = Some(i + 1);
                    break;
                }
            }
        }
        found.ok_or_else(|| "pubspec.yaml 里找不到 flutter assets 列表".to_string())?
    };

    let block: Vec<String> = wanted.iter().map(|w| format!("{indent}- {w}")).collect();
    lines.splice(anchor..anchor, block);
    let mut body = lines.join(newline);
    if text.ends_with('\n') || text.is_empty() {
        body.push_str(newline);
    }
    Ok(body)
}

fn ensure_media_dir(course_dir: &Path) -> Result<(), String> {
    let media = course_dir.join("media");
    if media.is_dir() {
        if let Ok(mut rd) = fs::read_dir(&media) {
            if rd.next().is_some() {
                return Ok(());
            }
        }
    }
    fs::create_dir_all(&media).map_err(|e| format!("创建 media/ 失败: {e}"))?;
    let keep = media.join(".gitkeep");
    if !keep.exists() {
        fs::write(&keep, "").map_err(|e| format!("创建 media/.gitkeep 失败: {e}"))?;
    }
    Ok(())
}

/// Register a repository-local course (`assets/courses/<dir>/`) as a built-in course:
/// applies `LanguageProfile` to `index.json`, upserts `assets/courses/manifest.json` (`"languages"`),
/// and idempotently updates `pubspec.yaml` + `media/.gitkeep`.
pub fn deliver_builtin_course(
    course_dir: &Path,
    language_code: &str,
    display_name: &str,
) -> Result<String, String> {
    let repo_root = find_workspace_or_repo_root(course_dir)
        .filter(|r| r.join("pubspec.yaml").is_file())
        .or_else(|| {
            course_dir
                .ancestors()
                .find(|a| a.join("pubspec.yaml").is_file())
                .map(Path::to_path_buf)
        })
        .ok_or_else(|| "未检测到 Flutter 仓库根目录（缺少 pubspec.yaml）".to_string())?;

    let dir_name = repo_course_dir_name(course_dir, &repo_root)
        .ok_or_else(|| "这门课不在仓库的 assets/courses/<目录>/ 里，不能登记为内置课，请改用「导出 .turnapack」".to_string())?;

    let index_path = course_dir.join("index.json");
    let raw_index = fs::read_to_string(&index_path)
        .map_err(|e| format!("无法读取 index.json：{e}"))?;
    let mut index_val: Value = serde_json::from_str(&raw_index)
        .map_err(|e| format!("无法解析 index.json：{e}"))?;
    let index_obj = index_val
        .as_object_mut()
        .ok_or_else(|| "index.json 必须是对象".to_string())?;

    if !language_code.trim().is_empty() && !is_valid_language_code(language_code.trim()) {
        return Err(format!(
            "语言代码必须匹配 ^[a-z]{{2,3}}$（当前：{:?}）",
            language_code.trim()
        ));
    }

    let code = index_obj
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or(language_code)
        .trim()
        .to_string();
    let existing_entry = find_manifest_entry(&repo_root, &code);
    let display_override = (!display_name.trim().is_empty()).then_some(display_name.trim());
    let profile = resolve_language_profile(
        index_obj,
        existing_entry.as_ref(),
        display_override,
        None,
    )?;

    let before_index = index_obj.clone();
    apply_language_profile(index_obj, &profile);
    if *index_obj != before_index {
        write_json_atomic(&index_path, &index_val)
            .map_err(|e| format!("更新 index.json 失败：{e}"))?;
    }

    let manifest_path = repo_root.join("assets").join("courses").join("manifest.json");
    let mut doc: Value = if manifest_path.is_file() {
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("无法读取 manifest.json：{e}"))?;
        serde_json::from_str(&raw).map_err(|e| format!("无法解析 manifest.json：{e}"))?
    } else {
        json!({ "languages": [] })
    };
    let before_manifest = doc.clone();
    upsert_manifest_language(&mut doc, &profile, &dir_name)?;
    if doc != before_manifest {
        write_json_atomic(&manifest_path, &doc)
            .map_err(|e| format!("写入 assets/courses/manifest.json 失败: {e}"))?;
    }

    let pubspec_path = repo_root.join("pubspec.yaml");
    let original_pubspec = fs::read_to_string(&pubspec_path)
        .map_err(|e| format!("无法读取 pubspec.yaml：{e}"))?;
    let updated_pubspec = insert_course_asset_lines(&original_pubspec, &dir_name)?;
    if updated_pubspec != original_pubspec {
        ensure_media_dir(course_dir)?;
        let tmp = pubspec_path.with_extension("yaml.tmp");
        fs::write(&tmp, &updated_pubspec)
            .map_err(|e| format!("写入 pubspec.yaml 失败：{e}"))?;
        fs::rename(&tmp, &pubspec_path)
            .map_err(|e| format!("替换 pubspec.yaml 失败：{e}"))?;
    }

    Ok(format!(
        "已登记内置课 `{}`（目录 `{dir_name}`），并已更新 manifest.json 与 pubspec.yaml。请重新构建 App 生效。",
        profile.code
    ))
}

// ---------------------------------------------------------------------------
// `.turnapack` v1 (JSON) / v2 (ZIP) Export with `ll-<code>-` ID Rewriting
// ---------------------------------------------------------------------------

struct IdRewriter {
    prefix: String,
    forward: HashMap<String, String>,
    owners: HashMap<String, String>,
}

impl IdRewriter {
    fn new(code: &str) -> Self {
        Self {
            prefix: format!("ll-{code}-"),
            forward: HashMap::new(),
            owners: HashMap::new(),
        }
    }

    fn assign(&mut self, original: &str) -> Result<(), String> {
        if original.is_empty() {
            return Ok(());
        }
        if self.forward.contains_key(original) {
            return Ok(());
        }
        let rewritten = if original.starts_with(&self.prefix) {
            original.to_string()
        } else {
            format!("{}{}", self.prefix, original)
        };
        if let Some(owner) = self.owners.get(&rewritten) {
            if owner != original {
                return Err(format!(
                    "id 冲突：{owner:?} 与 {original:?} 都会变成 {rewritten:?}"
                ));
            }
        }
        self.forward.insert(original.to_string(), rewritten.clone());
        self.owners.insert(rewritten, original.to_string());
        Ok(())
    }
}

fn collect_ids_for_rewrite(node: &Value, rewriter: &mut IdRewriter) -> Result<(), String> {
    match node {
        Value::Object(map) => {
            for (key, value) in map {
                if (key == "id" || REFERENCE_STRING_KEYS.contains(&key.as_str()))
                    && value.is_string()
                {
                    if let Some(s) = value.as_str() {
                        if !s.is_empty() {
                            rewriter.assign(s)?;
                        }
                    }
                } else if REFERENCE_LIST_KEYS.contains(&key.as_str()) {
                    if let Some(arr) = value.as_array() {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                if !s.is_empty() {
                                    rewriter.assign(s)?;
                                }
                            }
                        }
                    }
                } else if key == "wordFormMap" {
                    if let Some(obj) = value.as_object() {
                        for target_id in obj.values() {
                            if let Some(s) = target_id.as_str() {
                                if !s.is_empty() {
                                    rewriter.assign(s)?;
                                }
                            }
                        }
                    }
                } else {
                    collect_ids_for_rewrite(value, rewriter)?;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_ids_for_rewrite(item, rewriter)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn apply_rewritten_ids(node: &mut Value, forward: &HashMap<String, String>) {
    match node {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if key == "id" || REFERENCE_STRING_KEYS.contains(&key.as_str()) {
                    if let Some(s) = value.as_str() {
                        if let Some(mapped) = forward.get(s) {
                            *value = Value::String(mapped.clone());
                        }
                    }
                } else if REFERENCE_LIST_KEYS.contains(&key.as_str()) {
                    if let Some(arr) = value.as_array_mut() {
                        for item in arr.iter_mut() {
                            if let Some(s) = item.as_str() {
                                if let Some(mapped) = forward.get(s) {
                                    *item = Value::String(mapped.clone());
                                }
                            }
                        }
                    }
                } else if key == "wordFormMap" {
                    if let Some(obj) = value.as_object_mut() {
                        for target in obj.values_mut() {
                            if let Some(s) = target.as_str() {
                                if let Some(mapped) = forward.get(s) {
                                    *target = Value::String(mapped.clone());
                                }
                            }
                        }
                    }
                } else if MEDIA_STRING_KEYS.contains(&key.as_str()) {
                    if let Some(s) = value.as_str() {
                        if let Some(mapped) = forward.get(s) {
                            *value = Value::String(mapped.clone());
                        }
                    }
                } else if MEDIA_LIST_KEYS.contains(&key.as_str()) {
                    if let Some(arr) = value.as_array_mut() {
                        for item in arr.iter_mut() {
                            if let Some(s) = item.as_str() {
                                if let Some(mapped) = forward.get(s) {
                                    *item = Value::String(mapped.clone());
                                }
                            }
                        }
                    }
                } else {
                    apply_rewritten_ids(value, forward);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                apply_rewritten_ids(item, forward);
            }
        }
        _ => {}
    }
}

/// Deep-clone a JSON value and prefix every course ID and reference with `ll-<code>-`.
/// Already-prefixed IDs stay intact; ID collisions return an error.
pub fn rewrite_turnapack_ids(node: &Value, code: &str) -> Result<Value, String> {
    if !is_valid_language_code(code) {
        return Err(format!("语言代码必须匹配 ^[a-z]{{2,3}}$（当前：{code:?}）"));
    }
    let mut copied = node.clone();
    let mut rewriter = IdRewriter::new(code);
    collect_ids_for_rewrite(&copied, &mut rewriter)?;
    apply_rewritten_ids(&mut copied, &rewriter.forward);
    Ok(copied)
}

fn is_allowed_media_ext(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    ALLOWED_IMAGE_EXTENSIONS.contains(&ext.as_str())
        || ALLOWED_AUDIO_EXTENSIONS.contains(&ext.as_str())
}

fn is_unsafe_media_relative(relative: &str) -> bool {
    relative.is_empty()
        || relative.starts_with('/')
        || relative.contains(':')
        || relative.starts_with("media/")
        || relative
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
}

fn record_turnapack_media_ref(raw: &str, out: &mut BTreeSet<String>) -> Result<(), String> {
    let text = raw.replace('\\', "/").trim().to_string();
    if let Some(relative) = text.strip_prefix("media/") {
        if is_unsafe_media_relative(relative) {
            return Err(format!("媒体路径无效：{text}"));
        }
        if !is_allowed_media_ext(Path::new(relative)) {
            return Err(format!("媒体扩展名不支持：{text}"));
        }
        out.insert(format!("media/{relative}"));
    }
    Ok(())
}

fn collect_turnapack_media_refs(node: &Value, out: &mut BTreeSet<String>) -> Result<(), String> {
    match node {
        Value::Object(map) => {
            for (k, v) in map {
                if MEDIA_STRING_KEYS.contains(&k.as_str()) {
                    if let Some(s) = v.as_str() {
                        record_turnapack_media_ref(s, out)?;
                    }
                } else if MEDIA_LIST_KEYS.contains(&k.as_str()) {
                    if let Some(arr) = v.as_array() {
                        for item in arr.iter().filter_map(Value::as_str) {
                            record_turnapack_media_ref(item, out)?;
                        }
                    }
                } else {
                    collect_turnapack_media_refs(v, out)?;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_turnapack_media_refs(item, out)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn collect_disk_media_files(course_dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let media_dir = course_dir.join("media");
    if !media_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if !name.starts_with('.') {
                    walk(base, &path, out)?;
                }
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel.split('/').any(|p| p.starts_with('.')) {
                    continue;
                }
                if is_allowed_media_ext(&path) {
                    out.push((format!("media/{rel}"), path));
                }
            }
        }
        Ok(())
    }
    walk(&media_dir, &media_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

#[derive(Serialize)]
struct VocabDocRef<'a> {
    version: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    language: &'a str,
    words: &'a [VocabEntry],
    #[serde(flatten)]
    extra: &'a BTreeMap<String, Value>,
}

#[derive(Serialize)]
struct ExpressionsDocRef<'a> {
    version: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    language: &'a str,
    expressions: &'a [ExpressionEntry],
    #[serde(flatten)]
    extra: &'a BTreeMap<String, Value>,
}

#[derive(Serialize)]
struct GrammarPointsDocRef<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    #[serde(rename = "grammarPoints")]
    grammar_points: &'a [GrammarPoint],
    #[serde(flatten)]
    extra: &'a BTreeMap<String, Value>,
}

fn load_documents_from_bundle(bundle: &CourseBundle) -> Result<Map<String, Value>, String> {
    let mut index = bundle.index.clone();
    project_section_shells(&mut index, &bundle.sections);

    let mut docs = Map::new();
    let index_val =
        serde_json::to_value(&index).map_err(|e| format!("序列化 index.json 失败：{e}"))?;
    docs.insert("index.json".to_string(), index_val);

    let language = index.language.as_str();
    let vocab_doc = VocabDocRef {
        version: bundle.vocab_version.max(1),
        language,
        words: &bundle.vocab,
        extra: &bundle.vocab_extra,
    };
    docs.insert(
        "vocab.json".to_string(),
        serde_json::to_value(&vocab_doc).map_err(|e| format!("序列化 vocab.json 失败：{e}"))?,
    );

    let expr_doc = ExpressionsDocRef {
        version: bundle.expressions_version.max(1),
        language,
        expressions: &bundle.expressions,
        extra: &bundle.expressions_extra,
    };
    docs.insert(
        "expressions.json".to_string(),
        serde_json::to_value(&expr_doc)
            .map_err(|e| format!("序列化 expressions.json 失败：{e}"))?,
    );

    let gp_doc = GrammarPointsDocRef {
        version: bundle.grammar_version,
        grammar_points: &bundle.grammar_points,
        extra: &bundle.grammar_extra,
    };
    docs.insert(
        "grammar_points.json".to_string(),
        serde_json::to_value(&gp_doc)
            .map_err(|e| format!("序列化 grammar_points.json 失败：{e}"))?,
    );

    let sections_by_id: HashMap<&str, &Section> = bundle
        .sections
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    for shell in &index.sections {
        let norm = shell.file.replace('\\', "/");
        if norm.is_empty() || norm.starts_with('/') || norm.split('/').any(|p| p == "..") {
            return Err(format!("章节文件路径无效：{norm:?}"));
        }
        let sec = sections_by_id
            .get(shell.id.as_str())
            .ok_or_else(|| format!("缺少章节文件 {norm}"))?;
        let v = serde_json::to_value(sec).map_err(|e| format!("序列化 {norm} 失败：{e}"))?;
        docs.insert(norm, v);
    }
    Ok(docs)
}

fn is_precompressed_media(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("mp3" | "jpg" | "jpeg" | "png" | "webp" | "ogg" | "m4a" | "aac" | "mp4")
    )
}

/// Options for `.turnapack` v1/v2 export (supports custom `display_name` and `license` overrides).
#[derive(Debug, Clone, Default)]
pub struct TurnapackOptions {
    pub display_name: Option<String>,
    pub license: Option<String>,
    pub repo_root: Option<PathBuf>,
}

impl TurnapackOptions {
    pub fn for_course(course_dir: &Path) -> Self {
        Self {
            display_name: None,
            license: None,
            repo_root: find_workspace_or_repo_root(course_dir),
        }
    }
}

/// Export a Flutter-compatible `.turnapack` (`turnapack/1` JSON when no media, or `turnapack/2` ZIP
/// with `pack.json` + `media/...` when media exists), rewriting all course IDs to `ll-<code>-`.
pub fn deliver_turnapack(
    bundle: &CourseBundle,
    course_dir: &Path,
    out_path: &Path,
    license: &str,
) -> Result<String, String> {
    let repo_root = find_workspace_or_repo_root(course_dir);
    deliver_turnapack_with_repo(bundle, course_dir, out_path, license, repo_root.as_deref())
}

pub fn deliver_turnapack_with_repo(
    bundle: &CourseBundle,
    course_dir: &Path,
    out_path: &Path,
    license: &str,
    repo_root: Option<&Path>,
) -> Result<String, String> {
    let opts = TurnapackOptions {
        display_name: None,
        license: (!license.trim().is_empty()).then(|| license.trim().to_string()),
        repo_root: repo_root.map(Path::to_path_buf),
    };
    deliver_turnapack_with_options(bundle, course_dir, out_path, &opts)
}

/// Export a `.turnapack` with full options (including custom `display_name` override).
pub fn deliver_turnapack_with_options(
    bundle: &CourseBundle,
    course_dir: &Path,
    out_path: &Path,
    options: &TurnapackOptions,
) -> Result<String, String> {
    let docs = load_documents_from_bundle(bundle)?;
    let index_obj = docs
        .get("index.json")
        .and_then(Value::as_object)
        .ok_or_else(|| "index.json 必须是对象".to_string())?;
    let display_override = options
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let license_override = options
        .license
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let profile = resolve_language_profile(index_obj, None, display_override, license_override)?;

    let reserved = builtin_codes(options.repo_root.as_deref())?;
    if reserved.contains(&profile.code) {
        return Err(format!(
            "语言代码 {} 是内置课，不能导出为外部包",
            profile.code
        ));
    }

    let rewritten = rewrite_turnapack_ids(&Value::Object(docs), &profile.code)?;
    let mut media_refs = BTreeSet::new();
    collect_turnapack_media_refs(&rewritten, &mut media_refs)?;
    let disk_media = collect_disk_media_files(course_dir)?;
    let use_zip = !media_refs.is_empty() || !disk_media.is_empty();

    let mut media_map: BTreeMap<String, PathBuf> = BTreeMap::new();
    for ref_path in &media_refs {
        let rel = ref_path.strip_prefix("media/").unwrap_or(ref_path);
        let disk = course_dir.join("media").join(rel);
        if !disk.is_file() {
            return Err(format!("缺少媒体文件 {ref_path}"));
        }
        media_map.insert(ref_path.clone(), disk);
    }
    for (arc, disk) in disk_media {
        media_map.entry(arc).or_insert(disk);
    }

    let substituted = profile.license_attribution.is_empty();
    let attribution = if substituted {
        profile.display_name.clone()
    } else {
        profile.license_attribution.clone()
    };
    if profile.display_name.is_empty() {
        return Err("导入要求 language.displayName 非空".to_string());
    }
    if profile.license_name.is_empty() || attribution.is_empty() {
        return Err("导入要求 license 的名称和署名都非空".to_string());
    }

    let mut lang_obj = Map::new();
    lang_obj.insert("code".to_string(), Value::String(profile.code.clone()));
    lang_obj.insert(
        "displayName".to_string(),
        Value::String(profile.display_name.clone()),
    );
    lang_obj.insert(
        "ttsLocale".to_string(),
        Value::String(profile.tts_locale.clone()),
    );
    lang_obj.insert(
        "nativeLabel".to_string(),
        Value::String(profile.native_label.clone()),
    );
    if !profile.signature_chars.is_empty() {
        lang_obj.insert(
            "signatureChars".to_string(),
            Value::String(profile.signature_chars.clone()),
        );
    }

    let format = if use_zip {
        "turnapack/2"
    } else {
        "turnapack/1"
    };
    let pack = json!({
        "format": format,
        "packVersion": 1,
        "language": Value::Object(lang_obj),
        "license": {
            "name": profile.license_name,
            "attribution": attribution,
            "link": profile.license_link,
        },
        "files": rewritten,
    });

    let mut destination = out_path.to_path_buf();
    if destination
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
        != Some("turnapack")
    {
        destination.set_extension("turnapack");
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    if !use_zip {
        let mut text = serde_json::to_string_pretty(&pack).map_err(|e| e.to_string())?;
        text.push('\n');
        let encoded = text.as_bytes();
        if encoded.len() > MAX_TURNAPACK_V1_BYTES {
            return Err("v1 包超过 20 MB，请改用带媒体的 v2 或缩小课程".to_string());
        }
        let tmp = destination.with_extension("turnapack.tmp");
        fs::write(&tmp, encoded).map_err(|e| format!("写出 .turnapack 失败：{e}"))?;
        fs::rename(&tmp, &destination).map_err(|e| format!("替换 .turnapack 失败：{e}"))?;
    } else {
        use zip::write::SimpleFileOptions;
        let tmp = destination.with_extension("turnapack.tmp");
        let file = fs::File::create(&tmp).map_err(|e| format!("创建 .turnapack 失败: {e}"))?;
        let mut zip = zip::ZipWriter::new(file);
        let deflated_opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let stored_opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

        let mut pack_text = serde_json::to_string_pretty(&pack).map_err(|e| e.to_string())?;
        pack_text.push('\n');
        zip.start_file("pack.json", deflated_opts)
            .map_err(|e| e.to_string())?;
        zip.write_all(pack_text.as_bytes())
            .map_err(|e| e.to_string())?;

        for (arc, src) in &media_map {
            if !arc.starts_with("media/") || arc.split('/').any(|p| p == "..") {
                return Err(format!("媒体路径无效：{arc}"));
            }
            let file_opts = if is_precompressed_media(src) {
                stored_opts
            } else {
                deflated_opts
            };
            zip.start_file(arc, file_opts).map_err(|e| e.to_string())?;
            let mut reader = fs::File::open(src)
                .map_err(|e| format!("读取媒体 {arc} 失败：{e}"))?;
            std::io::copy(&mut reader, &mut zip)
                .map_err(|e| format!("写入媒体 {arc} 失败：{e}"))?;
        }
        zip.finish().map_err(|e| e.to_string())?;

        let size = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        if size > MAX_TURNAPACK_V2_BYTES {
            let _ = fs::remove_file(&tmp);
            return Err("v2 包超过 80 MB".to_string());
        }
        fs::rename(&tmp, &destination).map_err(|e| format!("替换 .turnapack 失败：{e}"))?;
    }

    let note = if substituted {
        "许可署名为空，包内已用课程显示名占位（App 导入要求署名非空）。"
    } else {
        ""
    };
    Ok(format!(
        "已写出 {}（{format}，含 {} 个媒体文件）。在 App 里导入该文件即可。{note}",
        destination.display(),
        media_map.len()
    ))
}

/// Render a full 6-scope Markdown finalization & delivery report.
pub fn render_delivery_report_md(
    language: &str,
    diff: &ContentDiffSummary,
    media: &MediaGateReport,
) -> String {
    render_delivery_report_md_with_meta(language, None, None, diff, media)
}

/// Render a full 6-scope Markdown finalization & delivery report including course version
/// and validation error/warning summary when provided.
pub fn render_delivery_report_md_with_meta(
    language: &str,
    course_version: Option<u32>,
    validation_summary: Option<(usize, usize)>,
    diff: &ContentDiffSummary,
    media: &MediaGateReport,
) -> String {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let gate_str = if media.passed() {
        "✅ 通过（可定稿 / 交给 App）"
    } else {
        "❌ 阻断（存在缺失或未审校媒体）"
    };
    let version_line = course_version
        .map(|v| format!("- 课程清单版本：v{v}\n"))
        .unwrap_or_default();
    let val_line = validation_summary
        .map(|(errs, warns)| {
            let icon = if errs == 0 { "✅" } else { "❌" };
            format!("- 课程结构校验：{icon} {errs} 个错误 / {warns} 条警告\n")
        })
        .unwrap_or_default();
    let mut md = format!(
        "# Turna 课程定稿检查报告 ({language})\n\n\
         - 生成时间：{ts}\n\
         {version_line}\
         {val_line}\
         - 媒体硬门状态：**{gate_str}**\n\
         - 引用媒体：图片 {} 个，音频 {} 个\n\n\
         ## 1. 全域同 ID 内容 Diff（6 个域）\n\n\
         | 域 | 新增 | 删除 | 变更 | 未变化 |\n\
         | --- | ---: | ---: | ---: | ---: |\n\
         | 章节 (sections) | +{} | -{} | ~{} | {} |\n\
         | 单元 (units) | +{} | -{} | ~{} | {} |\n\
         | 课时 (lessons) | +{} | -{} | ~{} | {} |\n\
         | 词汇 (vocab) | +{} | -{} | ~{} | {} |\n\
         | 表达 (expressions) | +{} | -{} | ~{} | {} |\n\
         | 语法 (grammar_points) | +{} | -{} | ~{} | {} |\n\n\
         ## 2. 媒体硬门明细\n\n",
        media.total_images,
        media.total_audios,
        diff.sections_added,
        diff.sections_removed,
        diff.sections_changed,
        diff.sections_unchanged,
        diff.units_added,
        diff.units_removed,
        diff.units_changed,
        diff.units_unchanged,
        diff.added_lessons.len(),
        diff.removed_lessons.len(),
        diff.changed_lessons.len(),
        diff.unchanged_lessons,
        diff.vocab_added,
        diff.vocab_removed,
        diff.vocab_changed,
        diff.vocab_unchanged,
        diff.expressions_added,
        diff.expressions_removed,
        diff.expressions_changed,
        diff.expressions_unchanged,
        diff.grammar_added,
        diff.grammar_removed,
        diff.grammar_changed,
        diff.grammar_unchanged,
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
        for u in media.unused_manifest_entries.iter().take(50) {
            md.push_str(&format!("- `{u}`\n"));
        }
    }
    md
}
