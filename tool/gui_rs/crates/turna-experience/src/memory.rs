//! 3-Tier Experience Memory: SessionMemory, ProjectMemory, AuthorMemory.
//!
//! Mirrors the retired Python editor with:
//! - Secret & user-path redaction prior to disk persistence
//! - Per-project persistence under `<data_root>/experience_memory/project_<sha256_prefix>.json`
//!   (never writing new files into git-tracked `<course_dir>`, while reading/migrating legacy
//!   `<course_dir>/.experience_memory.json` if present)
//! - Per-lesson Surgeon style hints (R-07)
//! - Author style hints & language preferences + `/clear-profile` support

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Fast crash-safe atomic JSON write for non-critical UI preferences & memory caches:
/// sibling `.tmp` -> buffered write + flush -> atomic `rename` (no blocking `fsync`).
pub(crate) fn write_json_atomic_nosync<T: Serialize>(
    path: &Path,
    value: &T,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);

    {
        let f = fs::File::create(&tmp_path)?;
        let mut w = BufWriter::with_capacity(16 * 1024, f);
        serde_json::to_writer_pretty(&mut w, value).map_err(std::io::Error::other)?;
        w.write_all(b"\n")?;
        w.flush()?;
    }

    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        if fs::copy(&tmp_path, path).is_ok() {
            let _ = fs::remove_file(&tmp_path);
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(rename_err);
        }
    }
    Ok(())
}

#[inline]
fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

#[inline]
fn is_secret_prefix_token(clean: &str) -> bool {
    clean.len() >= 12
        && (starts_with_ignore_ascii_case(clean, "sk-")
            || starts_with_ignore_ascii_case(clean, "ghp_")
            || starts_with_ignore_ascii_case(clean, "gho_")
            || starts_with_ignore_ascii_case(clean, "xoxb-")
            || starts_with_ignore_ascii_case(clean, "ak-"))
}

const HOME_PATH_PREFIXES: [&str; 6] = [
    "C:\\Users\\",
    "c:\\Users\\",
    "C:/Users/",
    "c:/Users/",
    "/Users/",
    "/home/",
];

fn text_needs_redaction(input: &str) -> bool {
    if input.is_empty() {
        return false;
    }
    // 1. Check home directory path prefixes only if a slash/backslash exists
    if input.as_bytes().iter().any(|&b| b == b'/' || b == b'\\') {
        for prefix in HOME_PATH_PREFIXES {
            if let Some(idx) = input.find(prefix) {
                let after = idx + prefix.len();
                let rest = &input[after..];
                let end_rel = rest
                    .find(['\\', '/', ' ', '\n', '\r', '"', '\''])
                    .unwrap_or(rest.len());
                if end_rel > 0 && !input[idx..after + end_rel].ends_with("<user>") {
                    return true;
                }
            }
        }
    }
    // 2. Check Bearer tokens and secret prefixes only if any ASCII token cue exists
    let has_cue = input
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'-' | b'_' | b'b' | b'B'));
    if !has_cue {
        return false;
    }
    let mut prev_bearer = false;
    for part in input.split_whitespace() {
        let clean = part.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
        if prev_bearer {
            return true;
        }
        if clean.eq_ignore_ascii_case("bearer") {
            prev_bearer = true;
            continue;
        }
        if is_secret_prefix_token(clean) {
            return true;
        }
    }
    false
}

/// Redact API keys, bearer tokens, and absolute home directories before persisting memory text.
pub fn redact_memory_text(input: &str) -> String {
    if !text_needs_redaction(input) {
        return input.to_string();
    }
    let mut out = input.to_string();

    // 1. Scrub Bearer tokens and common secret prefixes
    let mut tokens: Vec<String> = Vec::new();
    let mut prev_bearer = false;
    for part in out.split_whitespace() {
        let clean = part.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
        if prev_bearer {
            tokens.push(clean.to_string());
            prev_bearer = false;
            continue;
        }
        if clean.eq_ignore_ascii_case("bearer") {
            prev_bearer = true;
            continue;
        }
        if is_secret_prefix_token(clean) {
            tokens.push(clean.to_string());
        }
    }
    for tok in tokens {
        out = out.replace(&tok, "[REDACTED]");
    }

    // 2. Scrub home directory paths (Windows backslashes/forward slashes, macOS, Linux)
    if out.as_bytes().iter().any(|&b| b == b'/' || b == b'\\') {
        for prefix in HOME_PATH_PREFIXES {
            while let Some(idx) = out.find(prefix) {
                let after = idx + prefix.len();
                let rest = &out[after..];
                let end_rel = rest
                    .find(['\\', '/', ' ', '\n', '\r', '"', '\''])
                    .unwrap_or(rest.len());
                if end_rel == 0 {
                    break;
                }
                let target = &out[idx..after + end_rel];
                if target.ends_with("<user>") {
                    break;
                }
                out = out.replacen(target, &format!("{prefix}<user>"), 1);
            }
        }
    }

    out
}

/// Ephemeral in-memory state for the active session (cleared on course switch).
#[derive(Debug, Clone, Default)]
pub struct SessionMemory {
    pub recent_intents: VecDeque<String>,
    pub rejected_suggestion_ids: VecDeque<String>,
    pub focus_trace: VecDeque<String>,
}

impl SessionMemory {
    /// Clear all ephemeral session state (called on course close / course switch).
    pub fn clear(&mut self) {
        self.recent_intents.clear();
        self.rejected_suggestion_ids.clear();
        self.focus_trace.clear();
    }

    pub fn push_intent(&mut self, intent: &str) {
        let cleaned = redact_memory_text(intent.trim());
        if cleaned.is_empty() {
            return;
        }
        self.recent_intents.push_front(cleaned);
        while self.recent_intents.len() > 30 {
            self.recent_intents.pop_back();
        }
    }

    pub fn push_rejected(&mut self, suggestion_id: &str) {
        if !self
            .rejected_suggestion_ids
            .iter()
            .any(|x| x == suggestion_id)
        {
            self.rejected_suggestion_ids
                .push_front(suggestion_id.to_string());
            while self.rejected_suggestion_ids.len() > 50 {
                self.rejected_suggestion_ids.pop_back();
            }
        }
    }

    pub fn push_focus(&mut self, node_label: &str) {
        if self.focus_trace.front().is_some_and(|f| f == node_label) {
            return;
        }
        self.focus_trace.push_front(node_label.to_string());
        while self.focus_trace.len() > 20 {
            self.focus_trace.pop_back();
        }
    }
}

/// Per-course memory persisted under `<data_root>/experience_memory/project_<sha256_prefix>.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectMemory {
    pub conventions: Vec<String>,
    pub ignored_findings: Vec<String>,
    pub pinned_nodes: Vec<String>,
    pub muted_rules: Vec<String>,
    /// R-07: per-lesson Surgeon style hints keyed by `lesson_id`.
    pub lesson_style_hints: BTreeMap<String, Vec<String>>,
}

impl ProjectMemory {
    /// Legacy in-course path (read-only migration fallback; never written by `MemoryStore`).
    pub fn file_path(course_dir: &Path) -> PathBuf {
        course_dir.join(".experience_memory.json")
    }

    /// Canonical out-of-tree persistence path:
    /// `<data_root>/experience_memory/project_<sha256_prefix>.json`.
    pub fn project_file_path(data_root: &Path, course_dir: &Path) -> PathBuf {
        let resolved =
            std::fs::canonicalize(course_dir).unwrap_or_else(|_| course_dir.to_path_buf());
        let key = resolved.to_string_lossy();
        let mut hasher = Sha256::new();
        hasher.update(key.as_bytes());
        let hex = format!("{:x}", hasher.finalize());
        data_root
            .join("experience_memory")
            .join(format!("project_{}.json", &hex[..24]))
    }

    fn needs_sanitization(&self) -> bool {
        if self.conventions.iter().any(|s| text_needs_redaction(s)) {
            return true;
        }
        for (lid, list) in &self.lesson_style_hints {
            let trimmed_lid = lid.trim();
            if trimmed_lid.is_empty()
                || trimmed_lid.len() != lid.len()
                || text_needs_redaction(trimmed_lid)
                || list.is_empty()
            {
                return true;
            }
            for s in list {
                let ts = s.trim();
                if ts.is_empty() || ts.len() != s.len() || text_needs_redaction(ts) {
                    return true;
                }
            }
        }
        false
    }

    fn sanitized(&self) -> Self {
        let mut hints: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (lid, list) in &self.lesson_style_hints {
            let clean_lid = redact_memory_text(lid.trim());
            if clean_lid.is_empty() {
                continue;
            }
            let clean_list: Vec<String> = list
                .iter()
                .map(|s| redact_memory_text(s.trim()))
                .filter(|s| !s.is_empty())
                .collect();
            if !clean_list.is_empty() {
                hints.insert(clean_lid, clean_list);
            }
        }
        ProjectMemory {
            conventions: self
                .conventions
                .iter()
                .map(|s| redact_memory_text(s))
                .collect(),
            ignored_findings: self.ignored_findings.clone(),
            pinned_nodes: self.pinned_nodes.clone(),
            muted_rules: self.muted_rules.clone(),
            lesson_style_hints: hints,
        }
    }

    /// Load from `<data_root>/experience_memory/project_<hash>.json`.
    /// If absent, reads and migrates legacy `<course_dir>/.experience_memory.json`
    /// into `<data_root>` without writing anything into `<course_dir>`.
    pub fn load_from_data_root(data_root: &Path, course_dir: &Path) -> Self {
        let new_path = Self::project_file_path(data_root, course_dir);
        if let Ok(raw) = std::fs::read_to_string(&new_path) {
            if let Ok(parsed) = serde_json::from_str::<ProjectMemory>(&raw) {
                return parsed;
            }
        }
        // Read-only legacy migration fallback
        let legacy_path = Self::file_path(course_dir);
        if let Ok(raw) = std::fs::read_to_string(&legacy_path) {
            if let Ok(parsed) = serde_json::from_str::<ProjectMemory>(&raw) {
                let _ = parsed.save_to_data_root(data_root, course_dir);
                return parsed;
            }
        }
        Self::default()
    }

    /// Save sanitized project memory to `<data_root>/experience_memory/project_<hash>.json`.
    pub fn save_to_data_root(&self, data_root: &Path, course_dir: &Path) -> Result<(), String> {
        let path = Self::project_file_path(data_root, course_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建项目记忆目录失败: {e}"))?;
        }
        if self.needs_sanitization() {
            write_json_atomic_nosync(&path, &self.sanitized())
        } else {
            write_json_atomic_nosync(&path, self)
        }
        .map_err(|e| format!("保存项目记忆失败: {e}"))
    }

    /// Direct legacy loader (kept for backward compatibility with direct callers).
    pub fn load(course_dir: &Path) -> Self {
        let path = Self::file_path(course_dir);
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Direct legacy saver (kept for backward compatibility with direct callers).
    pub fn save(&self, course_dir: &Path) -> Result<(), String> {
        let path = Self::file_path(course_dir);
        if self.needs_sanitization() {
            write_json_atomic_nosync(&path, &self.sanitized())
        } else {
            write_json_atomic_nosync(&path, self)
        }
        .map_err(|e| format!("保存项目记忆失败: {e}"))
    }

    pub fn add_convention(&mut self, note: &str) {
        let clean = redact_memory_text(note.trim());
        if !clean.is_empty() && !self.conventions.contains(&clean) {
            self.conventions.push(clean);
            if self.conventions.len() > 50 {
                self.conventions.remove(0);
            }
        }
    }

    /// R-07: Record a per-lesson Surgeon style hint (deduped, redacted, capped at 8 per lesson).
    pub fn record_lesson_style(&mut self, lesson_id: &str, hint: &str) {
        let lid = redact_memory_text(lesson_id.trim());
        let clean = redact_memory_text(hint.trim());
        if lid.is_empty() || clean.is_empty() {
            return;
        }
        let entry = self.lesson_style_hints.entry(lid).or_default();
        entry.retain(|existing| existing != &clean);
        entry.push(clean);
        const MAX_HINTS_PER_LESSON: usize = 8;
        if entry.len() > MAX_HINTS_PER_LESSON {
            let excess = entry.len() - MAX_HINTS_PER_LESSON;
            entry.drain(0..excess);
        }
    }

    /// R-07: Retrieve recorded Surgeon style hints for `lesson_id` (oldest first).
    pub fn get_lesson_style_hints(&self, lesson_id: &str) -> Vec<String> {
        let lid = lesson_id.trim();
        if lid.is_empty() {
            return Vec::new();
        }
        self.lesson_style_hints
            .get(lid)
            .cloned()
            .unwrap_or_default()
    }
}

/// Cross-project author preference profile persisted at `<data_dir>/author_profile.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthorMemory {
    pub preferred_templates: HashMap<String, u32>,
    pub slash_frequency: HashMap<String, u32>,
    pub muted_rules: Vec<String>,
    pub notes: Vec<String>,
    /// Cross-course author phrasing/pedagogy style hints (redacted, capped at 16).
    pub style_hints: Vec<String>,
    /// Cross-course language preferences (e.g. `{"tr": "casual", "source_lang": "zh-CN"}`).
    pub language_prefs: BTreeMap<String, String>,
}

impl AuthorMemory {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn add_style_hint(&mut self, hint: &str) {
        let clean = redact_memory_text(hint.trim());
        if clean.is_empty() {
            return;
        }
        self.style_hints.retain(|x| x != &clean);
        self.style_hints.push(clean);
        const MAX_STYLE_HINTS: usize = 16;
        if self.style_hints.len() > MAX_STYLE_HINTS {
            let excess = self.style_hints.len() - MAX_STYLE_HINTS;
            self.style_hints.drain(0..excess);
        }
    }

    pub fn set_language_pref(&mut self, key: &str, value: &str) {
        let k = redact_memory_text(key.trim());
        let v = redact_memory_text(value.trim());
        if k.is_empty() || v.is_empty() {
            return;
        }
        self.language_prefs.insert(k, v);
    }

    fn needs_sanitization(&self) -> bool {
        self.notes.iter().any(|n| text_needs_redaction(n))
            || self.style_hints.iter().any(|h| text_needs_redaction(h))
            || self
                .language_prefs
                .iter()
                .any(|(k, v)| text_needs_redaction(k) || text_needs_redaction(v))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !self.needs_sanitization() {
            return write_json_atomic_nosync(path, self)
                .map_err(|e| format!("保存作者画像失败: {e}"));
        }
        let sanitized = AuthorMemory {
            preferred_templates: self.preferred_templates.clone(),
            slash_frequency: self.slash_frequency.clone(),
            muted_rules: self.muted_rules.clone(),
            notes: self.notes.iter().map(|n| redact_memory_text(n)).collect(),
            style_hints: self
                .style_hints
                .iter()
                .map(|h| redact_memory_text(h))
                .collect(),
            language_prefs: self
                .language_prefs
                .iter()
                .map(|(k, v)| (redact_memory_text(k), redact_memory_text(v)))
                .collect(),
        };
        write_json_atomic_nosync(path, &sanitized).map_err(|e| format!("保存作者画像失败: {e}"))
    }

    pub fn clear_file(&mut self, path: Option<&Path>) -> Result<(), String> {
        *self = Self::default();
        if let Some(p) = path {
            if p.exists() {
                std::fs::remove_file(p).map_err(|e| format!("删除作者画像文件失败: {e}"))?;
            }
        }
        Ok(())
    }
}

/// Combined 3-tier memory container.
#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    pub session: SessionMemory,
    pub project: ProjectMemory,
    pub author: AuthorMemory,
    pub author_profile_path: Option<PathBuf>,
    pub data_root: Option<PathBuf>,
    pub course_dir: Option<PathBuf>,
}

impl MemoryStore {
    /// Construct a `MemoryStore` rooted at `<data_root>`:
    /// - Author profile lives at `<data_root>/author_profile.json`
    /// - Project memory lives at `<data_root>/experience_memory/project_<sha256_prefix>.json`
    pub fn with_data_root(data_root: PathBuf) -> Self {
        let author_path = data_root.join("author_profile.json");
        let author = AuthorMemory::load(&author_path);
        Self {
            session: SessionMemory::default(),
            project: ProjectMemory::default(),
            author,
            author_profile_path: Some(author_path),
            data_root: Some(data_root),
            course_dir: None,
        }
    }

    /// Backward-compatible constructor from an explicit author profile path.
    /// Derives `data_root` from `path.parent()` so `ProjectMemory` is persisted outside `<course_dir>`.
    pub fn with_author_path(path: PathBuf) -> Self {
        let data_root = path.parent().map(Path::to_path_buf);
        let author = AuthorMemory::load(&path);
        Self {
            session: SessionMemory::default(),
            project: ProjectMemory::default(),
            author,
            author_profile_path: Some(path),
            data_root,
            course_dir: None,
        }
    }

    /// Compute the active out-of-tree project memory file path (if both `data_root` and `course_dir` are set).
    pub fn project_memory_path(&self) -> Option<PathBuf> {
        match (&self.data_root, &self.course_dir) {
            (Some(root), Some(dir)) => Some(ProjectMemory::project_file_path(root, dir)),
            _ => None,
        }
    }

    /// Attach a course directory; clears ephemeral `SessionMemory` when switching courses,
    /// and loads/migrates `ProjectMemory` from `<data_root>/experience_memory/project_<hash>.json`
    /// without writing new files into `<course_dir>`.
    pub fn attach_course(&mut self, course_dir: &Path, persist_project: bool) {
        if self
            .course_dir
            .as_deref()
            .is_some_and(|prev| prev != course_dir)
        {
            self.session.clear();
        }
        self.course_dir = Some(course_dir.to_path_buf());
        if persist_project {
            if let Some(ref root) = self.data_root {
                self.project = ProjectMemory::load_from_data_root(root, course_dir);
            } else {
                self.project = ProjectMemory::load(course_dir);
            }
        } else {
            self.project = ProjectMemory::default();
        }
    }

    pub fn clear_session(&mut self) {
        self.session.clear();
    }

    pub fn record_lesson_style(&mut self, lesson_id: &str, hint: &str, persist_project: bool) {
        self.project.record_lesson_style(lesson_id, hint);
        self.save_project(persist_project);
    }

    pub fn get_lesson_style_hints(&self, lesson_id: &str) -> Vec<String> {
        self.project.get_lesson_style_hints(lesson_id)
    }

    pub fn record_author_style(&mut self, hint: &str, persist_author: bool) {
        self.author.add_style_hint(hint);
        if persist_author {
            if let Some(ref p) = self.author_profile_path {
                let _ = self.author.save(p);
            }
        }
    }

    pub fn set_language_pref(&mut self, key: &str, value: &str, persist_author: bool) {
        self.author.set_language_pref(key, value);
        if persist_author {
            if let Some(ref p) = self.author_profile_path {
                let _ = self.author.save(p);
            }
        }
    }

    pub fn record_slash(&mut self, cmd: &str, persist_author: bool) {
        *self
            .author
            .slash_frequency
            .entry(cmd.to_lowercase())
            .or_insert(0) += 1;
        if persist_author {
            if let Some(ref p) = self.author_profile_path {
                let _ = self.author.save(p);
            }
        }
    }

    pub fn record_template_use(&mut self, template: &str, persist_author: bool) {
        *self
            .author
            .preferred_templates
            .entry(template.to_string())
            .or_insert(0) += 1;
        if persist_author {
            if let Some(ref p) = self.author_profile_path {
                let _ = self.author.save(p);
            }
        }
    }

    /// Persist `ProjectMemory` strictly under `<data_root>/experience_memory/project_<hash>.json`
    /// (never writing into git-tracked `<course_dir>`).
    pub fn save_project(&self, persist_project: bool) {
        if persist_project {
            if let (Some(ref root), Some(ref dir)) = (&self.data_root, &self.course_dir) {
                let _ = self.project.save_to_data_root(root, dir);
            }
        }
    }

    pub fn clear_author_profile(&mut self) -> Result<(), String> {
        let path = self.author_profile_path.clone();
        self.author.clear_file(path.as_deref())
    }
}
