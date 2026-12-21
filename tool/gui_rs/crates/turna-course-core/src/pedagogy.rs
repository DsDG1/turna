//! Deterministic SLA pedagogy rules & lesson evaluator.
//!
//! Faithfully mirrors `tool/course_pedagogy.py` so `NativeCourseValidator`,
//! `health.rs`, and `turna-ai`'s 6-dimension quality scorer share one canonical rule engine.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::model::{Lesson, VocabEntry};

pub const MIN_SUB_LESSON_ITEMS: usize = 12;
pub const MAX_SUB_LESSON_ITEMS: usize = 15;
pub const MIN_NEW_WORD_DISTANCE: usize = 3;
pub const REVIEW_POOL_SIZE: usize = 18;
pub const REVIEW_MIN_ITEMS: usize = 15;
pub const REVIEW_MAX_ITEMS: usize = 16;
pub const INTRO_MAX_WORD_MEANING_MCQ: usize = 2;
pub const PRACTICE_MAX_WORD_MEANING_MCQ: usize = 0;
pub const INTRO_MIN_SENTENCE_RATIO: f64 = 0.55;
pub const PRACTICE_MIN_SENTENCE_RATIO: f64 = 0.80;
pub const SPEAK_MIN_SENTENCE_RATIO: f64 = 0.75;

#[derive(Debug, Clone, Copy)]
pub struct LevelRule {
    pub min_new_words: usize,
    pub max_new_words: usize,
    pub sentence_words: usize,
}

pub fn level_rule(level: &str) -> LevelRule {
    let lv = level.trim();
    if lv.eq_ignore_ascii_case("A1") {
        LevelRule {
            min_new_words: 4,
            max_new_words: 8,
            sentence_words: 8,
        }
    } else if lv.eq_ignore_ascii_case("A2") {
        LevelRule {
            min_new_words: 6,
            max_new_words: 12,
            sentence_words: 12,
        }
    } else if lv.eq_ignore_ascii_case("B1") {
        LevelRule {
            min_new_words: 8,
            max_new_words: 15,
            sentence_words: 18,
        }
    } else if lv.eq_ignore_ascii_case("B2") {
        LevelRule {
            min_new_words: 10,
            max_new_words: 18,
            sentence_words: 24,
        }
    } else if lv.eq_ignore_ascii_case("C1") {
        LevelRule {
            min_new_words: 10,
            max_new_words: 20,
            sentence_words: 30,
        }
    } else if lv.eq_ignore_ascii_case("C2") {
        LevelRule {
            min_new_words: 10,
            max_new_words: 24,
            sentence_words: 40,
        }
    } else {
        LevelRule {
            min_new_words: 4,
            max_new_words: 8,
            sentence_words: 8,
        }
    }
}

pub fn is_valid_cefr_level(level: &str) -> bool {
    matches!(level.trim(), "A1" | "A2" | "B1" | "B2" | "C1" | "C2")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedagogyFinding {
    pub code: String,
    pub message: String,
    pub severity: String, // "warning" | "error"
}

impl PedagogyFinding {
    fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            severity: "warning".to_string(),
        }
    }
}

const NON_MEANING_MCQ_MARKERS: &[&str] = &["字母", "拼写", "念什么", "读音", "原本来自", "本义"];
const NEGATION_WORDS: &[&str] = &["hayır", "değil", "non", "no"];
const YES_NO_PARTICLES: &[&str] = &["evet", "hayır", "oui", "non", "yes", "no"];
const LISTEN_ORDER_MARKERS: &[&str] = &[
    "第",
    "先",
    "后",
    "最后",
    "开头",
    "结尾",
    "Ayşe",
    "Müşteri",
    "店主",
    "店员",
    "顾客",
];

pub fn is_production_type(rt: &str) -> bool {
    matches!(
        rt,
        "fillBlank" | "translateSentence" | "reorderSentence" | "readAloud"
    )
}

pub fn is_choice_type(rt: &str) -> bool {
    matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq")
}

pub fn is_gradable_pedagogy_item(item: &Value) -> bool {
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("");
    !matches!(rt, "showWord" | "listenOnly" | "ankiCard" | "ankiHtmlCard")
}

#[inline]
fn is_latin_char(ch: char) -> bool {
    let c = ch as u32;
    (0x0041..=0x005A).contains(&c)
        || (0x0061..=0x007A).contains(&c)
        || (0x00C0..=0x024F).contains(&c)
        || (0x1E00..=0x1EFF).contains(&c)
}

/// Zero-allocation count of Latin word runs in `text`.
pub fn latin_token_count(text: &str) -> usize {
    let mut count = 0usize;
    let mut in_word = false;
    for ch in text.chars() {
        if is_latin_char(ch) {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    count
}

pub fn latin_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if is_latin_char(ch) {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn contains_cjk(text: &str) -> bool {
    text.chars()
        .any(|ch| (0x4E00..=0x9FFF).contains(&(ch as u32)))
}

pub fn target_token_count(text: &str) -> usize {
    let n = latin_token_count(text);
    if n > 0 {
        return n;
    }
    let mut count = 0usize;
    let mut in_tok = false;
    for ch in text.chars() {
        let is_sep = ch.is_whitespace()
            || matches!(
                ch,
                '.' | ','
                    | '!'
                    | '?'
                    | ';'
                    | ':'
                    | '"'
                    | '\''
                    | '’'
                    | '‘'
                    | '“'
                    | '”'
                    | '«'
                    | '»'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '…'
                    | '—'
                    | '–'
                    | '-'
                    | '。'
                    | '，'
                    | '！'
                    | '？'
                    | '；'
                    | '：'
                    | '（'
                    | '）'
                    | '【'
                    | '】'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
            );
        if is_sep {
            in_tok = false;
        } else if !in_tok {
            count += 1;
            in_tok = true;
        }
    }
    count
}

/// Precomputed lowercase term -> POS/tag role map for fast batch pedagogy evaluation.
pub type VocabRoleMap = HashMap<String, String>;

pub fn build_vocab_role_map(vocab: &[VocabEntry]) -> VocabRoleMap {
    let mut roles = HashMap::with_capacity(vocab.len());
    for w in vocab {
        let term = w.term.trim();
        if term.is_empty() {
            continue;
        }
        let pos = w.extra.get("pos").and_then(Value::as_str).unwrap_or("");
        let fallback_tag = w.tags.first().map(String::as_str).unwrap_or("");
        let role = if !pos.trim().is_empty() {
            pos.trim().to_lowercase()
        } else {
            fallback_tag.trim().to_lowercase()
        };
        if !role.is_empty() {
            roles.insert(term.to_lowercase(), role);
        }
    }
    roles
}

#[inline]
fn has_unsupported_fill_blank_media_rt(item: &Value) -> bool {
    for key in ["imageAssets", "audioAssets"] {
        if let Some(arr) = item.get(key).and_then(Value::as_array) {
            for v in arr {
                let s = v.as_str().unwrap_or("").trim();
                if !s.is_empty() && s.contains('/') && !s.contains("://") {
                    return true;
                }
            }
        }
    }
    false
}

pub fn has_unsupported_fill_blank_media(item: &Value) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("fillBlank") {
        return false;
    }
    has_unsupported_fill_blank_media_rt(item)
}

#[inline]
fn any_latin_token(text: &str, mut pred: impl FnMut(&str) -> bool) -> bool {
    let mut start: Option<usize> = None;
    for (i, ch) in text.char_indices() {
        if is_latin_char(ch) {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            if pred(&text[s..i]) {
                return true;
            }
        }
    }
    if let Some(s) = start {
        if pred(&text[s..]) {
            return true;
        }
    }
    false
}

fn is_ambiguous_fill_blank_rt(item: &Value, role_map: &HashMap<String, String>) -> bool {
    if role_map.is_empty() {
        return false;
    }
    // Check cheapest disqualifiers first before allocating choices/peers/sentence lowercase.
    if item
        .get("hint")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        return false;
    }
    let sentence = item.get("sentence").and_then(Value::as_str).unwrap_or("");
    if contains_cjk(sentence) {
        return false;
    }
    let ans = item
        .get("answer")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if ans.is_empty() {
        return false;
    }
    let Some(raw_choices) = item.get("choices").and_then(Value::as_array) else {
        return false;
    };
    let non_empty_choices = raw_choices
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .count();
    if non_empty_choices < 2 {
        return false;
    }
    let ans_low = ans.to_lowercase();
    let Some(ans_role) = role_map.get(&ans_low) else {
        return false;
    };
    let mut peers: Vec<String> = Vec::new();
    for s in raw_choices.iter().filter_map(Value::as_str) {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cl = trimmed.to_lowercase();
        if cl != ans_low && role_map.get(&cl) == Some(ans_role) {
            peers.push(cl);
        }
    }
    if peers.is_empty() {
        return false;
    }
    if YES_NO_PARTICLES.contains(&ans_low.as_str())
        && peers.iter().all(|p| YES_NO_PARTICLES.contains(&p.as_str()))
        && sentence.contains('?')
    {
        return false;
    }
    let sent_low = sentence.to_lowercase();
    let mut has_negation = false;
    let ans_in_sent = any_latin_token(&sent_low, |tok| {
        if tok == ans_low {
            return true;
        }
        if !has_negation && NEGATION_WORDS.contains(&tok) {
            has_negation = true;
        }
        false
    });
    if ans_in_sent {
        return false;
    }
    if !has_negation {
        return true;
    }
    let all_peers_in_sent = peers
        .iter()
        .all(|p| any_latin_token(&sent_low, |tok| tok == p.as_str()));
    !all_peers_in_sent
}

pub fn is_ambiguous_fill_blank(item: &Value, role_map: &HashMap<String, String>) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("fillBlank") {
        return false;
    }
    is_ambiguous_fill_blank_rt(item, role_map)
}

/// Exact zero-allocation equivalent of `(?i)(^|[^\p{L}\p{N}_])<needle>([^\p{L}\p{N}_]|$)`
/// on already-lowercased strings.
#[inline]
fn contains_unicode_word_boundary(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let is_word_char = |c: char| c.is_alphanumeric() || c == '_';
    let mut start_from = 0usize;
    while let Some(rel) = haystack[start_from..].find(needle) {
        let start = start_from + rel;
        let end = start + needle.len();
        let before_ok = start == 0
            || !haystack[..start]
                .chars()
                .next_back()
                .is_some_and(is_word_char);
        let after_ok =
            end == haystack.len() || !haystack[end..].chars().next().is_some_and(is_word_char);
        if before_ok && after_ok {
            return true;
        }
        if let Some(ch) = haystack[start..].chars().next() {
            start_from = start + ch.len_utf8();
        } else {
            break;
        }
    }
    false
}

/// Zero-allocation equivalent of `Regex::new(r"[=＝]\s*_+")`.
#[inline]
fn has_equals_then_underscore(s: &str) -> bool {
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '=' || ch == '＝' {
            for next in chars.clone() {
                if next.is_whitespace() {
                    continue;
                }
                if next == '_' {
                    return true;
                }
                break;
            }
        }
    }
    false
}

fn is_ambiguous_listen_pick_prelowered(item: &Value, t_low: &str) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("listenAndPick") || t_low.is_empty()
    {
        return false;
    }
    let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
    if LISTEN_ORDER_MARKERS.iter().any(|m| prompt.contains(m)) {
        return false;
    }
    let mut matched = 0usize;
    let mut opt_buf = String::new();
    if let Some(opts) = item.get("options").and_then(Value::as_array) {
        for opt in opts {
            let raw = opt.as_str().unwrap_or("").trim();
            if raw.is_empty() {
                continue;
            }
            opt_buf.clear();
            for ch in raw.chars() {
                for lc in ch.to_lowercase() {
                    opt_buf.push(lc);
                }
            }
            if contains_unicode_word_boundary(t_low, &opt_buf) {
                matched += 1;
                if matched >= 2 {
                    return true;
                }
            }
        }
    }
    false
}

pub fn is_ambiguous_listen_pick(item: &Value, transcript: &str) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("listenAndPick")
        || transcript.trim().is_empty()
    {
        return false;
    }
    let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
    if LISTEN_ORDER_MARKERS.iter().any(|m| prompt.contains(m)) {
        return false;
    }
    let t_low = transcript.to_lowercase();
    is_ambiguous_listen_pick_prelowered(item, &t_low)
}

#[inline]
fn is_pseudo_fill_blank_rt(item: &Value) -> bool {
    let sentence = item.get("sentence").and_then(Value::as_str).unwrap_or("");
    if !sentence.contains("___") {
        return true;
    }
    if has_equals_then_underscore(sentence) {
        return true;
    }
    latin_token_count(sentence) == 0
}

pub fn is_pseudo_fill_blank(item: &Value) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("fillBlank") {
        return false;
    }
    is_pseudo_fill_blank_rt(item)
}

#[inline]
fn is_single_word_meaning_mcq_rt(item: &Value) -> bool {
    let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
    if NON_MEANING_MCQ_MARKERS.iter().any(|m| prompt.contains(m)) {
        return false;
    }
    let p_latin = latin_token_count(prompt);
    if p_latin > 1 {
        return false;
    }
    let opt_latin_max = item
        .get("options")
        .and_then(Value::as_array)
        .map(|a| {
            let mut max_n = 0usize;
            for v in a {
                let n = latin_token_count(v.as_str().unwrap_or(""));
                if n > max_n {
                    max_n = n;
                    if (p_latin == 1 && max_n >= 1) || max_n >= 2 {
                        break;
                    }
                }
            }
            max_n
        })
        .unwrap_or(0);
    (p_latin == 1 && opt_latin_max == 0) || (p_latin == 0 && opt_latin_max == 1)
}

pub fn is_single_word_meaning_mcq(item: &Value) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("multipleChoice") {
        return false;
    }
    is_single_word_meaning_mcq_rt(item)
}

#[inline]
fn fill_blank_sentence_level_non_pseudo(item: &Value) -> bool {
    // Non-pseudo fillBlank guarantees `sentence` has `___` (>= 1 blank run) and `>= 1` Latin token.
    // Replacing each `_+` run with `" " + answer + " "` yields `s_latin + blank_runs * a_latin`
    // Latin tokens, which is `>= 2` iff `s_latin >= 2 || a_latin >= 1`.
    let sentence = item.get("sentence").and_then(Value::as_str).unwrap_or("");
    if latin_token_count(sentence) >= 2 {
        return true;
    }
    let answer = item.get("answer").and_then(Value::as_str).unwrap_or("");
    latin_token_count(answer) >= 1
}

#[inline]
fn choice_item_has_multi_latin(item: &Value) -> bool {
    let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
    if latin_token_count(prompt) >= 2 {
        return true;
    }
    item.get("options")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|o| latin_token_count(o.as_str().unwrap_or("")) >= 2)
        })
}

#[inline]
fn is_sentence_level_other_rt(item: &Value, rt: &str) -> bool {
    match rt {
        "reorderSentence" => item
            .get("correct")
            .and_then(Value::as_array)
            .is_some_and(|a| a.len() >= 2),
        "translateSentence" | "typeTheWord" | "dictation" => {
            let exp = item.get("expected").and_then(Value::as_str).unwrap_or("");
            target_token_count(exp) >= 2
        }
        "readAloud" => {
            let tt = item.get("targetText").and_then(Value::as_str).unwrap_or("");
            target_token_count(tt) >= 2
        }
        "readingMcq" | "readingTrueFalse" | "readingShortAnswer" => true,
        "multiSelect" | "listenAndPick" => choice_item_has_multi_latin(item),
        _ => false,
    }
}

pub fn is_sentence_level_item(item: &Value) -> bool {
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("");
    if matches!(rt, "showWord" | "listenOnly" | "ankiCard" | "ankiHtmlCard") {
        return false;
    }
    match rt {
        "fillBlank" => !is_pseudo_fill_blank_rt(item) && fill_blank_sentence_level_non_pseudo(item),
        "multipleChoice" => {
            !is_single_word_meaning_mcq_rt(item) && choice_item_has_multi_latin(item)
        }
        _ => is_sentence_level_other_rt(item, rt),
    }
}

fn first_non_empty_str<'a>(item: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .filter_map(|k| item.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
}

fn item_signature(item: &Value) -> String {
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let stem = first_non_empty_str(
        item,
        &["prompt", "sentence", "source", "statement", "targetText"],
    );
    let ans = if is_choice_type(rt) {
        let opts = item.get("options").and_then(Value::as_array);
        let ci = item.get("correctIndex").and_then(Value::as_i64);
        match (opts, ci) {
            (Some(a), Some(i)) if i >= 0 && (i as usize) < a.len() => {
                a[i as usize].as_str().unwrap_or("").to_string()
            }
            (_, Some(i)) => i.to_string(),
            _ => String::new(),
        }
    } else if rt == "multiSelect" {
        let opts = item.get("options").and_then(Value::as_array);
        let idxs = item.get("correctIndices").and_then(Value::as_array);
        match (opts, idxs) {
            (Some(a), Some(is)) => is
                .iter()
                .filter_map(Value::as_i64)
                .filter_map(|i| a.get(i as usize).and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("|"),
            _ => String::new(),
        }
    } else if rt == "reorderSentence" {
        item.get("correct")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    } else {
        ["answer", "expected", "expectedAnswer"]
            .iter()
            .filter_map(|k| item.get(*k))
            .filter_map(|v| match v {
                Value::Null => None,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t.to_string())
                    }
                }
                other => Some(other.to_string()),
            })
            .next()
            .unwrap_or_default()
    };
    format!("{rt}\x1f{stem}\x1f{ans}")
}

trait FindingSink {
    fn push_warning(&mut self, code: &'static str, message: impl FnOnce() -> String);
}

struct CollectSink(Vec<PedagogyFinding>);

impl FindingSink for CollectSink {
    #[inline]
    fn push_warning(&mut self, code: &'static str, message: impl FnOnce() -> String) {
        self.0.push(PedagogyFinding::warning(code, message()));
    }
}

struct CountSink(usize);

impl FindingSink for CountSink {
    #[inline]
    fn push_warning(&mut self, _code: &'static str, _message: impl FnOnce() -> String) {
        self.0 += 1;
    }
}

#[derive(Clone, Copy)]
enum ContainerLabel<'a> {
    SubLesson { sub_id: &'a str, lesson_id: &'a str },
    Lesson(&'a str),
}

impl std::fmt::Display for ContainerLabel<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SubLesson { sub_id, lesson_id } => {
                write!(f, "SubLesson {sub_id} in lesson {lesson_id}")
            }
            Self::Lesson(lesson_id) => write!(f, "Lesson {lesson_id}"),
        }
    }
}

#[derive(Default)]
struct ContainerPedagogyAcc<'a> {
    pseudo_preview: [&'a str; 3],
    pseudo_count: usize,
    unsupported_preview: [&'a str; 3],
    unsupported_count: usize,
    ambig_preview: [&'a str; 3],
    ambig_count: usize,
    word_mcq_count: usize,
    gradable_count: usize,
    sentence_count: usize,
}

impl<'a> ContainerPedagogyAcc<'a> {
    #[inline]
    fn item_id(item: &'a Value) -> &'a str {
        item.get("id")
            .and_then(Value::as_str)
            .unwrap_or("<unknown>")
    }

    #[inline]
    fn feed(
        &mut self,
        item: &'a Value,
        check_word_mcq: bool,
        check_ratio: bool,
        role_map: &HashMap<String, String>,
        check_choice_ambiguity: bool,
    ) {
        let rt = item
            .get("runtimeType")
            .and_then(Value::as_str)
            .unwrap_or("");
        match rt {
            "fillBlank" => {
                let is_pseudo = is_pseudo_fill_blank_rt(item);
                if is_pseudo {
                    if self.pseudo_count < 3 {
                        self.pseudo_preview[self.pseudo_count] = Self::item_id(item);
                    }
                    self.pseudo_count += 1;
                }
                if has_unsupported_fill_blank_media_rt(item) {
                    if self.unsupported_count < 3 {
                        self.unsupported_preview[self.unsupported_count] = Self::item_id(item);
                    }
                    self.unsupported_count += 1;
                }
                if check_choice_ambiguity
                    && !role_map.is_empty()
                    && is_ambiguous_fill_blank_rt(item, role_map)
                {
                    if self.ambig_count < 3 {
                        self.ambig_preview[self.ambig_count] = Self::item_id(item);
                    }
                    self.ambig_count += 1;
                }
                if check_ratio {
                    self.gradable_count += 1;
                    if !is_pseudo && fill_blank_sentence_level_non_pseudo(item) {
                        self.sentence_count += 1;
                    }
                }
            }
            "multipleChoice" => {
                if check_word_mcq || check_ratio {
                    let is_sw_mcq = is_single_word_meaning_mcq_rt(item);
                    if check_word_mcq && is_sw_mcq {
                        self.word_mcq_count += 1;
                    }
                    if check_ratio {
                        self.gradable_count += 1;
                        if !is_sw_mcq && choice_item_has_multi_latin(item) {
                            self.sentence_count += 1;
                        }
                    }
                }
            }
            "showWord" | "listenOnly" | "ankiCard" | "ankiHtmlCard" => {}
            _ => {
                if check_ratio {
                    self.gradable_count += 1;
                    if is_sentence_level_other_rt(item, rt) {
                        self.sentence_count += 1;
                    }
                }
            }
        }
    }

    fn finish<S: FindingSink>(
        self,
        label: ContainerLabel<'_>,
        max_word_mcq: Option<usize>,
        min_sentence_ratio: Option<f64>,
        min_gradable_for_ratio: usize,
        sink: &mut S,
    ) {
        if self.pseudo_count > 0 {
            let n = self.pseudo_count.min(3);
            let preview_slice = &self.pseudo_preview[..n];
            sink.push_warning("pseudo_fill_blank", || {
                format!(
                    "{label} contains pseudo fillBlank item(s) without target-language sentence context: {}",
                    preview_slice.join(", ")
                )
            });
        }

        if self.unsupported_count > 0 {
            let n = self.unsupported_count.min(3);
            let preview_slice = &self.unsupported_preview[..n];
            sink.push_warning("fill_blank_unsupported_media", || {
                format!(
                    "{label} has fillBlank item(s) with bundled media paths that FillBlankRenderer ignores: {}",
                    preview_slice.join(", ")
                )
            });
        }

        if self.ambig_count > 0 {
            let n = self.ambig_count.min(3);
            let preview_slice = &self.ambig_preview[..n];
            sink.push_warning("ambiguous_fill_blank", || {
                format!(
                    "{label} has fillBlank item(s) where multiple choices fit without context or hint: {}",
                    preview_slice.join(", ")
                )
            });
        }

        if let Some(max_mcq) = max_word_mcq {
            if self.word_mcq_count > max_mcq {
                let count = self.word_mcq_count;
                sink.push_warning("single_word_choice_overload", || {
                    format!(
                        "{label} has {count} single-word meaning MCQ(s); maximum allowed is {max_mcq}"
                    )
                });
            }
        }

        if let Some(min_ratio) = min_sentence_ratio {
            if self.gradable_count >= min_gradable_for_ratio {
                let ratio = self.sentence_count as f64 / self.gradable_count as f64;
                if ratio < min_ratio {
                    let sentence_cnt = self.sentence_count;
                    let gradable_cnt = self.gradable_count;
                    sink.push_warning("sentence_ratio_low", || {
                        format!(
                            "{label} sentence-level ratio is {sentence_cnt}/{gradable_cnt} ({:.0}%); minimum target is {:.0}%",
                            ratio * 100.0,
                            min_ratio * 100.0
                        )
                    });
                }
            }
        }
    }
}

#[inline]
fn has_any_interaction_containers(lesson: &Lesson) -> bool {
    let c = &lesson.content;
    [
        "subLessons",
        "stages",
        "listeningPhases",
        "items",
        "questions",
    ]
    .iter()
    .any(|k| {
        c.get(*k)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    })
}

fn evaluate_lesson_pedagogy_impl<S: FindingSink>(
    lesson: &Lesson,
    level: &str,
    role_map: &VocabRoleMap,
    sink: &mut S,
) {
    if !has_any_interaction_containers(lesson) {
        return;
    }

    let lesson_id = if lesson.id.is_empty() {
        "<unknown>"
    } else {
        lesson.id.as_str()
    };
    let template = lesson.template.as_deref().unwrap_or("");

    if matches!(template, "intro" | "practice") {
        let min_ratio = if template == "intro" {
            INTRO_MIN_SENTENCE_RATIO
        } else {
            PRACTICE_MIN_SENTENCE_RATIO
        };
        let max_mcq = if template == "intro" {
            INTRO_MAX_WORD_MEANING_MCQ
        } else {
            PRACTICE_MAX_WORD_MEANING_MCQ
        };
        if let Some(subs) = lesson.content.get("subLessons").and_then(Value::as_array) {
            let mut introduced: HashSet<&str> = HashSet::new();
            for sub in subs {
                let sub_id = sub.get("id").and_then(Value::as_str).unwrap_or("<unknown>");
                let mut sub_len = 0usize;
                if let Some(stages) = sub.get("stages").and_then(Value::as_array) {
                    for st in stages {
                        if let Some(its) = st.get("items").and_then(Value::as_array) {
                            sub_len += its.iter().filter(|v| v.is_object()).count();
                        }
                    }
                }
                if !(MIN_SUB_LESSON_ITEMS..=MAX_SUB_LESSON_ITEMS).contains(&sub_len) {
                    sink.push_warning("sublesson_length", || {
                        format!(
                            "SubLesson {sub_id} in lesson {lesson_id} has {sub_len} items; target is {MIN_SUB_LESSON_ITEMS}–{MAX_SUB_LESSON_ITEMS}"
                        )
                    });
                }

                introduced.clear();
                let mut last_intro_idx: Option<usize> = None;
                let mut has_production = false;
                let mut acc = ContainerPedagogyAcc::default();
                let mut index = 0usize;

                if let Some(stages) = sub.get("stages").and_then(Value::as_array) {
                    for st in stages {
                        if let Some(its) = st.get("items").and_then(Value::as_array) {
                            for item in its.iter().filter(|v| v.is_object()) {
                                let rt = item
                                    .get("runtimeType")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if rt == "showWord" {
                                    let wid =
                                        item.get("wordId").and_then(Value::as_str).unwrap_or("");
                                    if !wid.is_empty() && introduced.insert(wid) {
                                        if let Some(prev_idx) = last_intro_idx {
                                            if index.saturating_sub(prev_idx)
                                                < MIN_NEW_WORD_DISTANCE
                                            {
                                                sink.push_warning("new_word_spacing", || {
                                                    format!(
                                                        "SubLesson {sub_id} introduces {wid} fewer than {} items after the previous new word",
                                                        MIN_NEW_WORD_DISTANCE - 1
                                                    )
                                                });
                                            }
                                        }
                                        last_intro_idx = Some(index);
                                    }
                                } else if !has_production && is_production_type(rt) {
                                    has_production = true;
                                }
                                acc.feed(item, true, true, role_map, true);
                                index += 1;
                            }
                        }
                    }
                }

                if sub_len > 0 && !has_production {
                    sink.push_warning("production_missing", || {
                        format!("SubLesson {sub_id} has no direct production item")
                    });
                }
                acc.finish(
                    ContainerLabel::SubLesson { sub_id, lesson_id },
                    Some(max_mcq),
                    Some(min_ratio),
                    8,
                    sink,
                );
            }
        }
    }

    match template {
        "review" | "mastery" => {
            let mut acc = ContainerPedagogyAcc::default();
            let is_review = template == "review";
            let mut seen = if is_review {
                Some(HashSet::new())
            } else {
                None
            };
            let mut dupes = 0usize;
            crate::health::for_each_lesson_interaction(lesson, |item| {
                acc.feed(item, true, true, role_map, true);
                if let Some(ref mut s) = seen {
                    if !s.insert(item_signature(item)) {
                        dupes += 1;
                    }
                }
            });
            acc.finish(
                ContainerLabel::Lesson(lesson_id),
                Some(PRACTICE_MAX_WORD_MEANING_MCQ),
                Some(PRACTICE_MIN_SENTENCE_RATIO),
                8,
                sink,
            );
            if dupes > 0 {
                sink.push_warning("duplicate_pool_items", || {
                    format!(
                        "Review lesson {lesson_id} has {dupes} duplicate question(s) in its pool"
                    )
                });
            }
        }
        "dialogue" => {
            let mut acc = ContainerPedagogyAcc::default();
            crate::health::for_each_lesson_interaction(lesson, |item| {
                acc.feed(item, true, true, role_map, true);
            });
            acc.finish(
                ContainerLabel::Lesson(lesson_id),
                Some(PRACTICE_MAX_WORD_MEANING_MCQ),
                Some(SPEAK_MIN_SENTENCE_RATIO),
                4,
                sink,
            );
        }
        "listening" => {
            let mut acc = ContainerPedagogyAcc::default();
            crate::health::for_each_lesson_interaction(lesson, |item| {
                acc.feed(item, false, false, role_map, false);
            });
            acc.finish(ContainerLabel::Lesson(lesson_id), None, None, 0, sink);
            if let Some(phases) = lesson
                .content
                .get("listeningPhases")
                .and_then(Value::as_array)
            {
                for phase in phases {
                    let transcript = phase
                        .get("transcript")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if transcript.trim().is_empty() {
                        continue;
                    }
                    let Some(pitems) = phase.get("items").and_then(Value::as_array) else {
                        continue;
                    };
                    let pid = phase
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("<unknown>");
                    let mut t_low_cache: Option<String> = None;
                    for item in pitems {
                        if item.get("runtimeType").and_then(Value::as_str) != Some("listenAndPick")
                        {
                            continue;
                        }
                        let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
                        if LISTEN_ORDER_MARKERS.iter().any(|m| prompt.contains(m)) {
                            continue;
                        }
                        let t_low = t_low_cache.get_or_insert_with(|| transcript.to_lowercase());
                        if is_ambiguous_listen_pick_prelowered(item, t_low) {
                            let iid = item
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("<unknown>");
                            sink.push_warning("ambiguous_listen_pick", || {
                                format!(
                                    "Lesson {lesson_id} phase {pid} has listenAndPick item {iid} whose prompt does not disambiguate multiple options present in transcript"
                                )
                            });
                        }
                    }
                }
            }
        }
        "legacy" => {
            let mut total_cnt = 0usize;
            let mut all_read_aloud = true;
            crate::health::for_each_lesson_interaction(lesson, |item| {
                total_cnt += 1;
                if item.get("runtimeType").and_then(Value::as_str) != Some("readAloud") {
                    all_read_aloud = false;
                }
            });
            if total_cnt >= 4 && all_read_aloud {
                let mut acc = ContainerPedagogyAcc::default();
                crate::health::for_each_lesson_interaction(lesson, |item| {
                    acc.feed(item, false, true, role_map, true);
                });
                acc.finish(
                    ContainerLabel::Lesson(lesson_id),
                    None,
                    Some(SPEAK_MIN_SENTENCE_RATIO),
                    4,
                    sink,
                );
            }
        }
        _ => {}
    }

    let rules = level_rule(level);
    let is_intro = template == "intro";
    let mut choice_count = 0usize;
    let mut first_pos: Option<i64> = None;
    let mut all_same_pos = true;
    let mut introduced_ids: HashSet<&str> = HashSet::new();
    let mut has_long_translation = false;

    crate::health::for_each_lesson_interaction(lesson, |item| {
        let rt = item
            .get("runtimeType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if is_choice_type(rt) {
            if let Some(ci) = item.get("correctIndex").and_then(Value::as_i64) {
                choice_count += 1;
                match first_pos {
                    None => first_pos = Some(ci),
                    Some(p) if p != ci => all_same_pos = false,
                    _ => {}
                }
            }
        } else if is_intro && rt == "showWord" {
            if let Some(wid) = item.get("wordId").and_then(Value::as_str) {
                if !wid.is_empty() {
                    introduced_ids.insert(wid);
                }
            }
        } else if rt == "translateSentence" {
            let expected = item.get("expected").and_then(Value::as_str).unwrap_or("");
            if expected.split_whitespace().count() > rules.sentence_words {
                has_long_translation = true;
            }
        }
    });

    if choice_count >= 3 && all_same_pos {
        if let Some(pos) = first_pos {
            sink.push_warning("answer_position", || {
                format!("Lesson {lesson_id} puts every choice answer at index {pos}")
            });
        }
    }

    if is_intro && introduced_ids.len() > rules.max_new_words {
        let count = introduced_ids.len();
        sink.push_warning("level_word_budget", || {
            format!(
                "Lesson {lesson_id} introduces {count} words; {level} target maximum is {}",
                rules.max_new_words
            )
        });
    }

    if has_long_translation {
        crate::health::for_each_lesson_interaction(lesson, |item| {
            if item.get("runtimeType").and_then(Value::as_str) != Some("translateSentence") {
                return;
            }
            let expected = item.get("expected").and_then(Value::as_str).unwrap_or("");
            if expected.split_whitespace().count() > rules.sentence_words {
                let iid = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("<unknown>");
                sink.push_warning("level_sentence_length", || {
                    format!(
                        "Translation {iid} exceeds the {level} sentence guide of {} words",
                        rules.sentence_words
                    )
                });
            }
        });
    }
}

/// Evaluate all SLA pedagogy rules on a single lesson (mirrors `course_pedagogy.py:evaluate_lesson_pedagogy`).
pub fn evaluate_lesson_pedagogy(
    lesson: &Lesson,
    level: &str,
    vocab: &[VocabEntry],
) -> Vec<PedagogyFinding> {
    let role_map = build_vocab_role_map(vocab);
    evaluate_lesson_pedagogy_with_roles(lesson, level, &role_map)
}

/// Fast batch variant of `evaluate_lesson_pedagogy` reusing a prebuilt `VocabRoleMap`
/// across all lessons in a course (`O(V)` once instead of `O(L * V)`).
pub fn evaluate_lesson_pedagogy_with_roles(
    lesson: &Lesson,
    level: &str,
    role_map: &VocabRoleMap,
) -> Vec<PedagogyFinding> {
    let mut sink = CollectSink(Vec::new());
    evaluate_lesson_pedagogy_impl(lesson, level, role_map, &mut sink);
    sink.0
}

/// Zero-allocation warning count matching `evaluate_lesson_pedagogy_with_roles(lesson, level, role_map).len()`.
pub fn count_lesson_pedagogy_warnings(
    lesson: &Lesson,
    level: &str,
    role_map: &VocabRoleMap,
) -> usize {
    let mut sink = CountSink(0);
    evaluate_lesson_pedagogy_impl(lesson, level, role_map, &mut sink);
    sink.0
}

/// Deterministically rotate distractors and place the correct option at `preferred_index % len`.
pub fn arrange_choice(
    options: &[String],
    correct_index: usize,
    seed: &str,
    preferred_index: usize,
) -> Result<(Vec<String>, usize), String> {
    if options.is_empty() || correct_index >= options.len() {
        return Err("options and correctIndex must describe one correct option".to_string());
    }
    let target = preferred_index % options.len();
    let correct = options[correct_index].clone();
    let mut distractors: Vec<String> = options
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != correct_index)
        .map(|(_, o)| o.clone())
        .collect();
    if !distractors.is_empty() {
        let digest = Sha256::digest(seed.as_bytes());
        let shift = (digest[0] as usize) % distractors.len();
        distractors.rotate_left(shift);
    }
    distractors.insert(target, correct);
    Ok((distractors, target))
}

/// Canonical Phase Two pedagogy prompt block injected into AI generation prompts.
pub fn phase_two_prompt_block() -> String {
    format!(
        "Phase Two 教学配方（硬约束）：\n\
1. 每个独立子课 {MIN_SUB_LESSON_ITEMS}–{MAX_SUB_LESSON_ITEMS} 个 items；不要把一个词拆成一个三题子课。\n\
2. 以真实句子的直接运用为主，展示、识别和产出交错；每个子课至少包含 fillBlank / translateSentence / reorderSentence 之一。\n\
3. 严控孤立单词选义单选：intro 每子课最多 {INTRO_MAX_WORD_MEANING_MCQ} 道，practice / review / mastery / dialogue 不出孤立单词选义题。\n\
4. 禁止「词 = _____」等号式伪填空；fillBlank 必须是目标语句或双轮对话中的真实语境挖空。\n\
5. 句子级可作答题占比底线：intro ≥ {:.0}%，practice / review / mastery ≥ {:.0}%，dialogue / 开口 ≥ {:.0}%；复习题池禁止重复题。\n\
6. 两个首次新词之间至少隔 {} 个 items，禁止连续甩词卡。\n\
7. 单选与多选的正确选项位置要分散，并同步重算 correctIndex/correctIndices。\n\
8. 教学说明使用中文；复习只使用前置课已经学过的词和结构。\n\
9. 随机复习使用平铺 stages + reviewPolicy，题池约 {REVIEW_POOL_SIZE} 题，每次抽 {REVIEW_MIN_ITEMS}–{REVIEW_MAX_ITEMS} 题，不与 subLessons 混用。\n\
10. 自读唯一解检验：逐个代入 fillBlank 候选词与选择题选项，确认仅有唯一答案在语法搭配或上下句语境中成立；fillBlank 不挂 assets/ 图片，多词听力 listenAndPick 须指明第几个词或说话人。",
        INTRO_MIN_SENTENCE_RATIO * 100.0,
        PRACTICE_MIN_SENTENCE_RATIO * 100.0,
        SPEAK_MIN_SENTENCE_RATIO * 100.0,
        MIN_NEW_WORD_DISTANCE - 1,
    )
}

/// Distractor quality rules block mirroring the retired Python editor.
pub fn distractor_rules_block() -> &'static str {
    "选择题干扰项规则：\n\
1. 提供 4 个选项时，正确项唯一；options 内不要重复字符串。\n\
2. 干扰项与正确项词性相近、长度接近，优先近义/主题相关词。\n\
3. 不要用明显错误编码、空串或与题干语言不一致的乱码当唯一干扰策略。\n\
4. correctIndex / correctIndices 必须指向真实正确选项。\n\
5. 逐一代入通读：fillBlank 的 choices 与选择题的 options 放进题干后，除标准答案外其余干扰项必须在词性搭配或上下句语境（如否定改点、时间问候）上不成立，严禁出现「三个都能填」；多词音频的听力题必须指明第几个词或说话人。"
}

/// Language-specific pedagogy block mirroring `ai_pedagogy.py:language_pack_block`.
pub fn language_pack_block(language: &str) -> &'static str {
    match language.trim().to_ascii_lowercase().as_str() {
        "turkish" | "tr" | "tr-tr" | "türkçe" | "turkce" => {
            "目标语 Turkish 注意：\n\
1. 专名与问候保持正确大小写（如 Merhaba、Teşekkürler）。\n\
2. 元音和谐：后缀形式与词干元音一致（不要混用错误变体当干扰项的唯一手段）。\n\
3. 敬语/通称：A1 可用 sen；涉及礼貌场景可出现 siz，并在题干说明。\n\
4. 干扰项优先用同词性近义/近形词，避免无意义的乱码拼写。"
        }
        _ => {
            "目标语通用注意：\n\
1. term 必须是目标语正确形式；translation 用源语言（提示语言）。\n\
2. 干扰项与正确项词性、长度接近；禁止四个选项里三个明显荒谬。\n\
3. 不要输出无法朗读的乱码或空 translation。"
        }
    }
}

/// CEFR level guidance block mirroring `ai_pedagogy.py:level_guide_block`.
pub fn level_guide_block(level: &str) -> String {
    let raw = level.trim().to_ascii_uppercase();
    let norm = if raw.starts_with("A2") {
        "A2"
    } else if raw.starts_with("B1") {
        "B1"
    } else if raw.starts_with("B2") {
        "B2"
    } else {
        "A1"
    };
    let focus = match norm {
        "A2" => "巩固产出：fillBlank / reorderSentence / 对话 listening",
        "B1" => "综合运用：reading + multiSelect + 情境 translate",
        "B2" => "mastery 综合与阅读推断题",
        _ => "短句直接运用：showWord 隔题穿插 + 语境 fillBlank / 翻译拼句 reorderSentence / 短句 translateSentence；严控孤立单词选义题",
    };
    let rule = level_rule(norm);
    format!(
        "CEFR {norm} 约束（生成后由共享质量规则复核）：\n\
- 词汇量：每课新词 {}–{} 个\n\
- 句子：目标句不超过 {} 词\n\
- 重点：{focus}",
        rule.min_new_words, rule.max_new_words, rule.sentence_words
    )
}

/// Template gradient guidance mirroring `ai_pedagogy.py:template_gradient_block`.
pub fn template_gradient_block(template: &str) -> String {
    let tpl = template.trim();
    let line = match tpl {
        "intro" => "intro：先 showWord 展示，再少量认义并立即把新词放进短句挖空/拼句/翻译（少出单个词选意思，禁止「词 = _____」伪填空）。",
        "practice" => "practice：以完整短句和双轮对话产出为主（语境 fillBlank、拼句 reorderSentence、整句 translateSentence），不出孤立单词选义题。",
        "review" => "review：以句子级复现与对比为主，禁止孤立词义单选、伪填空与重复题。",
        "listening" => "listening：wordPairing → dialogue → summary 递进；听前有提示。",
        "reading" => "reading：短文 + 理解题（MCQ/判断/简答），生词先在文中可猜。",
        "mastery" => "mastery：综合测验，以完整句子产出与理解为主，覆盖本单元核心词与结构。",
        "dialogue" => "dialogue：双人情景对话轮次 + 1:1 互动回应题（fillBlank/translateSentence/readAloud），语境连贯。",
        "guide" => "guide：导览说明页（text/terms/classification/suffixBuilder/wordOrder）交互式入门讲解。",
        "legacy" => "legacy：保持题型自洽，优先可教性。",
        _ => "mixed：单元内按 intro→practice→listening/reading→mastery 梯度排布。",
    };
    format!("课型梯度：{line}")
}

/// Full pedagogy prompt block mirroring `ai_pedagogy.py:pedagogy_prompt_block`.
pub fn pedagogy_prompt_block(level: &str, language: &str, template: &str) -> String {
    [
        "## 教学法与质量约束".to_string(),
        level_guide_block(level),
        String::new(),
        template_gradient_block(template),
        String::new(),
        distractor_rules_block().to_string(),
        String::new(),
        language_pack_block(language).to_string(),
        String::new(),
        "复现：本课新词应在至少一道练习题中再次出现（不仅 showWord）。".to_string(),
        String::new(),
        phase_two_prompt_block(),
    ]
    .join("\n")
}
