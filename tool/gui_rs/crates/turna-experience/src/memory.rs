//! 3-Tier Experience Memory: SessionMemory, ProjectMemory, AuthorMemory.
//!
//! Mirrors `tool/gui/src/backend/experience/memory.py` with secret & user-path redaction
//! prior to disk persistence and `/clear-profile` support.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use turna_course_core::write_json_atomic;

/// Redact API keys, bearer tokens, and absolute home directories before persisting memory text.
pub fn redact_memory_text(input: &str) -> String {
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
        let lower = clean.to_ascii_lowercase();
        if (lower.starts_with("sk-") && clean.len() >= 12)
            || (lower.starts_with("ghp_") && clean.len() >= 12)
            || (lower.starts_with("gho_") && clean.len() >= 12)
            || (lower.starts_with("xoxb-") && clean.len() >= 12)
            || (lower.starts_with("ak-") && clean.len() >= 12)
        {
            tokens.push(clean.to_string());
        }
    }
    for tok in tokens {
        out = out.replace(&tok, "[REDACTED]");
    }

    // 2. Scrub home directory paths (Windows backslashes/forward slashes, macOS, Linux)
    for prefix in ["C:\\Users\\", "c:\\Users\\", "C:/Users/", "c:/Users/", "/Users/", "/home/"] {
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

    out
}

/// Ephemeral in-memory state for the active session.
#[derive(Debug, Clone, Default)]
pub struct SessionMemory {
    pub recent_intents: VecDeque<String>,
    pub rejected_suggestion_ids: VecDeque<String>,
    pub focus_trace: VecDeque<String>,
}

impl SessionMemory {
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
        if !self.rejected_suggestion_ids.iter().any(|x| x == suggestion_id) {
            self.rejected_suggestion_ids.push_front(suggestion_id.to_string());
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

/// Per-course memory persisted at `<course_dir>/.experience_memory.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectMemory {
    pub conventions: Vec<String>,
    pub ignored_findings: Vec<String>,
    pub pinned_nodes: Vec<String>,
    pub muted_rules: Vec<String>,
}

impl ProjectMemory {
    pub fn file_path(course_dir: &Path) -> PathBuf {
        course_dir.join(".experience_memory.json")
    }

    pub fn load(course_dir: &Path) -> Self {
        let path = Self::file_path(course_dir);
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, course_dir: &Path) -> Result<(), String> {
        let sanitized = ProjectMemory {
            conventions: self
                .conventions
                .iter()
                .map(|s| redact_memory_text(s))
                .collect(),
            ignored_findings: self.ignored_findings.clone(),
            pinned_nodes: self.pinned_nodes.clone(),
            muted_rules: self.muted_rules.clone(),
        };
        write_json_atomic(&Self::file_path(course_dir), &sanitized)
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
}

/// Cross-project author preference profile persisted at `<data_dir>/author_profile.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthorMemory {
    pub preferred_templates: HashMap<String, u32>,
    pub slash_frequency: HashMap<String, u32>,
    pub muted_rules: Vec<String>,
    pub notes: Vec<String>,
}

impl AuthorMemory {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let sanitized = AuthorMemory {
            preferred_templates: self.preferred_templates.clone(),
            slash_frequency: self.slash_frequency.clone(),
            muted_rules: self.muted_rules.clone(),
            notes: self.notes.iter().map(|n| redact_memory_text(n)).collect(),
        };
        write_json_atomic(path, &sanitized).map_err(|e| format!("保存作者画像失败: {e}"))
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
    pub course_dir: Option<PathBuf>,
}

impl MemoryStore {
    pub fn with_author_path(path: PathBuf) -> Self {
        let author = AuthorMemory::load(&path);
        Self {
            session: SessionMemory::default(),
            project: ProjectMemory::default(),
            author,
            author_profile_path: Some(path),
            course_dir: None,
        }
    }

    pub fn attach_course(&mut self, course_dir: &Path, persist_project: bool) {
        self.course_dir = Some(course_dir.to_path_buf());
        if persist_project {
            self.project = ProjectMemory::load(course_dir);
        } else {
            self.project = ProjectMemory::default();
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

    pub fn save_project(&self, persist_project: bool) {
        if persist_project {
            if let Some(ref dir) = self.course_dir {
                let _ = self.project.save(dir);
            }
        }
    }

    pub fn clear_author_profile(&mut self) -> Result<(), String> {
        let path = self.author_profile_path.clone();
        self.author.clear_file(path.as_deref())
    }
}
