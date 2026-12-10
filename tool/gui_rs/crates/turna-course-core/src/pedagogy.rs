//! Deterministic SLA pedagogy rules & lesson evaluator.
//!
//! Faithfully mirrors `tool/course_pedagogy.py` so `NativeCourseValidator`,
//! `health.rs`, and `turna-ai`'s 6-dimension quality scorer share one canonical rule engine.

use std::collections::{HashMap, HashSet};

use regex::Regex;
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
    match level.trim().to_uppercase().as_str() {
        "A1" => LevelRule { min_new_words: 4, max_new_words: 8, sentence_words: 8 },
        "A2" => LevelRule { min_new_words: 6, max_new_words: 12, sentence_words: 12 },
        "B1" => LevelRule { min_new_words: 8, max_new_words: 15, sentence_words: 18 },
        "B2" => LevelRule { min_new_words: 10, max_new_words: 18, sentence_words: 24 },
        "C1" => LevelRule { min_new_words: 10, max_new_words: 20, sentence_words: 30 },
        "C2" => LevelRule { min_new_words: 10, max_new_words: 24, sentence_words: 40 },
        _ => LevelRule { min_new_words: 4, max_new_words: 8, sentence_words: 8 },
    }
}

pub fn is_valid_cefr_level(level: &str) -> bool {
    matches!(
        level.trim(),
        "A1" | "A2" | "B1" | "B2" | "C1" | "C2"
    )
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
    "第", "先", "后", "最后", "开头", "结尾", "Ayşe", "Müşteri", "店主", "店员", "顾客",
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
    let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
    !matches!(rt, "showWord" | "listenOnly" | "ankiCard" | "ankiHtmlCard")
}

pub fn latin_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        let c = ch as u32;
        let is_latin = (0x0041..=0x005A).contains(&c)
            || (0x0061..=0x007A).contains(&c)
            || (0x00C0..=0x024F).contains(&c)
            || (0x1E00..=0x1EFF).contains(&c);
        if is_latin {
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
    let toks = latin_tokens(text);
    if !toks.is_empty() {
        return toks.len();
    }
    let cleaned: String = text
        .chars()
        .map(|ch| {
            if ".,!?;:\"'’‘“”«»()[]{}…—–-。，！？；：（）【】「」『』".contains(ch) {
                ' '
            } else {
                ch
            }
        })
        .collect();
    cleaned.split_whitespace().count()
}

fn vocab_role_map(vocab: &[VocabEntry]) -> HashMap<String, String> {
    let mut roles = HashMap::new();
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

pub fn has_unsupported_fill_blank_media(item: &Value) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("fillBlank") {
        return false;
    }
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

pub fn is_ambiguous_fill_blank(item: &Value, role_map: &HashMap<String, String>) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("fillBlank") || role_map.is_empty() {
        return false;
    }
    let choices: Vec<String> = item
        .get("choices")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let ans = item.get("answer").and_then(Value::as_str).unwrap_or("").trim();
    if choices.len() < 2 || ans.is_empty() {
        return false;
    }
    let ans_low = ans.to_lowercase();
    let Some(ans_role) = role_map.get(&ans_low) else {
        return false;
    };
    let peers: Vec<String> = choices
        .iter()
        .filter(|c| {
            let cl = c.to_lowercase();
            cl != ans_low && role_map.get(&cl) == Some(ans_role)
        })
        .cloned()
        .collect();
    if peers.is_empty() {
        return false;
    }
    let sentence = item.get("sentence").and_then(Value::as_str).unwrap_or("");
    if YES_NO_PARTICLES.contains(&ans_low.as_str())
        && peers
            .iter()
            .all(|p| YES_NO_PARTICLES.contains(&p.to_lowercase().as_str()))
        && sentence.contains('?')
    {
        return false;
    }
    let has_hint = item
        .get("hint")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_hint || contains_cjk(sentence) {
        return false;
    }
    let sent_words: HashSet<String> = latin_tokens(&sentence.to_lowercase())
        .into_iter()
        .collect();
    if sent_words.contains(&ans_low) {
        return false;
    }
    let has_negation = NEGATION_WORDS.iter().any(|w| sent_words.contains(*w));
    let all_peers_in_sent = peers.iter().all(|p| sent_words.contains(&p.to_lowercase()));
    !(has_negation && all_peers_in_sent)
}

pub fn is_ambiguous_listen_pick(item: &Value, transcript: &str) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("listenAndPick")
        || transcript.trim().is_empty()
    {
        return false;
    }
    let t_low = transcript.to_lowercase();
    let mut matched = 0usize;
    if let Some(opts) = item.get("options").and_then(Value::as_array) {
        for opt in opts {
            let o = opt.as_str().unwrap_or("").trim().to_lowercase();
            if o.is_empty() {
                continue;
            }
            let pat = format!(r"(^|[^\p{{L}}\p{{N}}_]){}([^\p{{L}}\p{{N}}_]|$)", regex::escape(&o));
            if Regex::new(&pat).is_ok_and(|re| re.is_match(&t_low)) {
                matched += 1;
            }
        }
    }
    if matched < 2 {
        return false;
    }
    let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
    !LISTEN_ORDER_MARKERS.iter().any(|m| prompt.contains(m))
}

pub fn is_pseudo_fill_blank(item: &Value) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("fillBlank") {
        return false;
    }
    let sentence = item.get("sentence").and_then(Value::as_str).unwrap_or("");
    if !sentence.contains("___") {
        return true;
    }
    if Regex::new(r"[=＝]\s*_+").is_ok_and(|re| re.is_match(sentence)) {
        return true;
    }
    let context = sentence.replace('_', " ");
    latin_tokens(&context).is_empty()
}

pub fn is_single_word_meaning_mcq(item: &Value) -> bool {
    if item.get("runtimeType").and_then(Value::as_str) != Some("multipleChoice") {
        return false;
    }
    let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
    if NON_MEANING_MCQ_MARKERS.iter().any(|m| prompt.contains(m)) {
        return false;
    }
    let p_latin = latin_tokens(prompt).len();
    let opt_latin_max = item
        .get("options")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| latin_tokens(v.as_str().unwrap_or("")).len())
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    (p_latin == 1 && opt_latin_max == 0) || (p_latin == 0 && opt_latin_max == 1)
}

pub fn is_sentence_level_item(item: &Value) -> bool {
    if !is_gradable_pedagogy_item(item) {
        return false;
    }
    let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
    match rt {
        "reorderSentence" => item
            .get("correct")
            .and_then(Value::as_array)
            .is_some_and(|a| a.len() >= 2),
        "fillBlank" => {
            if is_pseudo_fill_blank(item) {
                return false;
            }
            let sentence = item.get("sentence").and_then(Value::as_str).unwrap_or("");
            let answer = item.get("answer").and_then(Value::as_str).unwrap_or("");
            let filled = Regex::new(r"_+")
                .map(|re| re.replace_all(sentence, format!(" {answer} ")).to_string())
                .unwrap_or_else(|_| sentence.to_string());
            target_token_count(&filled) >= 2
        }
        "translateSentence" | "typeTheWord" | "dictation" => {
            let exp = item.get("expected").and_then(Value::as_str).unwrap_or("");
            target_token_count(exp) >= 2
        }
        "readAloud" => {
            let tt = item.get("targetText").and_then(Value::as_str).unwrap_or("");
            target_token_count(tt) >= 2
        }
        "readingMcq" | "readingTrueFalse" | "readingShortAnswer" => true,
        "multipleChoice" | "multiSelect" | "listenAndPick" => {
            if rt == "multipleChoice" && is_single_word_meaning_mcq(item) {
                return false;
            }
            let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("");
            if latin_tokens(prompt).len() >= 2 {
                return true;
            }
            item.get("options")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|o| latin_tokens(o.as_str().unwrap_or("")).len() >= 2))
        }
        _ => false,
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
    let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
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

#[allow(clippy::too_many_arguments)]
fn check_container_pedagogy(
    items: &[&Value],
    label: &str,
    max_word_mcq: Option<usize>,
    min_sentence_ratio: Option<f64>,
    min_gradable_for_ratio: usize,
    findings: &mut Vec<PedagogyFinding>,
    role_map: &HashMap<String, String>,
    check_choice_ambiguity: bool,
) {
    let pseudo_ids: Vec<&str> = items
        .iter()
        .filter(|i| is_pseudo_fill_blank(i))
        .map(|i| i.get("id").and_then(Value::as_str).unwrap_or("<unknown>"))
        .collect();
    if !pseudo_ids.is_empty() {
        let preview = pseudo_ids.iter().take(3).copied().collect::<Vec<_>>().join(", ");
        findings.push(PedagogyFinding::warning(
            "pseudo_fill_blank",
            format!("{label} contains pseudo fillBlank item(s) without target-language sentence context: {preview}"),
        ));
    }

    let unsupported_media: Vec<&str> = items
        .iter()
        .filter(|i| has_unsupported_fill_blank_media(i))
        .map(|i| i.get("id").and_then(Value::as_str).unwrap_or("<unknown>"))
        .collect();
    if !unsupported_media.is_empty() {
        let preview = unsupported_media.iter().take(3).copied().collect::<Vec<_>>().join(", ");
        findings.push(PedagogyFinding::warning(
            "fill_blank_unsupported_media",
            format!("{label} has fillBlank item(s) with bundled media paths that FillBlankRenderer ignores: {preview}"),
        ));
    }

    if check_choice_ambiguity && !role_map.is_empty() {
        let ambig: Vec<&str> = items
            .iter()
            .filter(|i| is_ambiguous_fill_blank(i, role_map))
            .map(|i| i.get("id").and_then(Value::as_str).unwrap_or("<unknown>"))
            .collect();
        if !ambig.is_empty() {
            let preview = ambig.iter().take(3).copied().collect::<Vec<_>>().join(", ");
            findings.push(PedagogyFinding::warning(
                "ambiguous_fill_blank",
                format!("{label} has fillBlank item(s) where multiple choices fit without context or hint: {preview}"),
            ));
        }
    }

    if let Some(max_mcq) = max_word_mcq {
        let count = items
            .iter()
            .filter(|i| is_single_word_meaning_mcq(i))
            .count();
        if count > max_mcq {
            findings.push(PedagogyFinding::warning(
                "single_word_choice_overload",
                format!("{label} has {count} single-word meaning MCQ(s); maximum allowed is {max_mcq}"),
            ));
        }
    }

    if let Some(min_ratio) = min_sentence_ratio {
        let gradable: Vec<&&Value> = items
            .iter()
            .filter(|i| is_gradable_pedagogy_item(i))
            .collect();
        if gradable.len() >= min_gradable_for_ratio {
            let sentence_cnt = gradable
                .iter()
                .filter(|i| is_sentence_level_item(i))
                .count();
            let ratio = sentence_cnt as f64 / gradable.len() as f64;
            if ratio < min_ratio {
                findings.push(PedagogyFinding::warning(
                    "sentence_ratio_low",
                    format!(
                        "{label} sentence-level ratio is {sentence_cnt}/{} ({:.0}%); minimum target is {:.0}%",
                        gradable.len(),
                        ratio * 100.0,
                        min_ratio * 100.0
                    ),
                ));
            }
        }
    }
}

/// Evaluate all SLA pedagogy rules on a single lesson (mirrors `course_pedagogy.py:evaluate_lesson_pedagogy`).
pub fn evaluate_lesson_pedagogy(
    lesson: &Lesson,
    level: &str,
    vocab: &[VocabEntry],
) -> Vec<PedagogyFinding> {
    let mut findings = Vec::new();
    let lesson_id = if lesson.id.is_empty() {
        "<unknown>"
    } else {
        lesson.id.as_str()
    };
    let template = lesson.template.as_deref().unwrap_or("");
    let role_map = vocab_role_map(vocab);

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
            for sub in subs {
                let sub_id = sub.get("id").and_then(Value::as_str).unwrap_or("<unknown>");
                let mut sub_items: Vec<&Value> = Vec::new();
                if let Some(stages) = sub.get("stages").and_then(Value::as_array) {
                    for st in stages {
                        if let Some(its) = st.get("items").and_then(Value::as_array) {
                            sub_items.extend(its.iter().filter(|v| v.is_object()));
                        }
                    }
                }
                if !(MIN_SUB_LESSON_ITEMS..=MAX_SUB_LESSON_ITEMS).contains(&sub_items.len()) {
                    findings.push(PedagogyFinding::warning(
                        "sublesson_length",
                        format!(
                            "SubLesson {sub_id} in lesson {lesson_id} has {} items; target is {MIN_SUB_LESSON_ITEMS}–{MAX_SUB_LESSON_ITEMS}",
                            sub_items.len()
                        ),
                    ));
                }
                let mut introduced: HashMap<&str, usize> = HashMap::new();
                for (index, item) in sub_items.iter().enumerate() {
                    if item.get("runtimeType").and_then(Value::as_str) != Some("showWord") {
                        continue;
                    }
                    let wid = item.get("wordId").and_then(Value::as_str).unwrap_or("");
                    if wid.is_empty() || introduced.contains_key(wid) {
                        continue;
                    }
                    if let Some(&prev_idx) = introduced.values().max() {
                        if index.saturating_sub(prev_idx) < MIN_NEW_WORD_DISTANCE {
                            findings.push(PedagogyFinding::warning(
                                "new_word_spacing",
                                format!(
                                    "SubLesson {sub_id} introduces {wid} fewer than {} items after the previous new word",
                                    MIN_NEW_WORD_DISTANCE - 1
                                ),
                            ));
                        }
                    }
                    introduced.insert(wid, index);
                }
                if !sub_items.is_empty()
                    && !sub_items.iter().any(|i| {
                        is_production_type(
                            i.get("runtimeType").and_then(Value::as_str).unwrap_or(""),
                        )
                    })
                {
                    findings.push(PedagogyFinding::warning(
                        "production_missing",
                        format!("SubLesson {sub_id} has no direct production item"),
                    ));
                }
                check_container_pedagogy(
                    &sub_items,
                    &format!("SubLesson {sub_id} in lesson {lesson_id}"),
                    Some(max_mcq),
                    Some(min_ratio),
                    8,
                    &mut findings,
                    &role_map,
                    true,
                );
            }
        }
    }

    let items = crate::health::iter_lesson_interactions(lesson);
    match template {
        "review" | "mastery" => {
            check_container_pedagogy(
                &items,
                &format!("Lesson {lesson_id}"),
                Some(PRACTICE_MAX_WORD_MEANING_MCQ),
                Some(PRACTICE_MIN_SENTENCE_RATIO),
                8,
                &mut findings,
                &role_map,
                true,
            );
            if template == "review" {
                let mut seen = HashSet::new();
                let mut dupes = 0usize;
                for item in &items {
                    if !seen.insert(item_signature(item)) {
                        dupes += 1;
                    }
                }
                if dupes > 0 {
                    findings.push(PedagogyFinding::warning(
                        "duplicate_pool_items",
                        format!("Review lesson {lesson_id} has {dupes} duplicate question(s) in its pool"),
                    ));
                }
            }
        }
        "dialogue" => {
            check_container_pedagogy(
                &items,
                &format!("Lesson {lesson_id}"),
                Some(PRACTICE_MAX_WORD_MEANING_MCQ),
                Some(SPEAK_MIN_SENTENCE_RATIO),
                4,
                &mut findings,
                &role_map,
                true,
            );
        }
        "listening" => {
            check_container_pedagogy(
                &items,
                &format!("Lesson {lesson_id}"),
                None,
                None,
                0,
                &mut findings,
                &role_map,
                false,
            );
            if let Some(phases) = lesson.content.get("listeningPhases").and_then(Value::as_array) {
                for phase in phases {
                    let pid = phase.get("id").and_then(Value::as_str).unwrap_or("<unknown>");
                    let transcript = phase.get("transcript").and_then(Value::as_str).unwrap_or("");
                    if let Some(pitems) = phase.get("items").and_then(Value::as_array) {
                        for item in pitems {
                            if is_ambiguous_listen_pick(item, transcript) {
                                let iid = item.get("id").and_then(Value::as_str).unwrap_or("<unknown>");
                                findings.push(PedagogyFinding::warning(
                                    "ambiguous_listen_pick",
                                    format!(
                                        "Lesson {lesson_id} phase {pid} has listenAndPick item {iid} whose prompt does not disambiguate multiple options present in transcript"
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
        }
        "legacy" if items.len() >= 4
            && items
                .iter()
                .all(|i| i.get("runtimeType").and_then(Value::as_str) == Some("readAloud")) =>
        {
            check_container_pedagogy(
                &items,
                &format!("Lesson {lesson_id}"),
                None,
                Some(SPEAK_MIN_SENTENCE_RATIO),
                4,
                &mut findings,
                &role_map,
                true,
            );
        }
        _ => {}
    }

    let positions: Vec<i64> = items
        .iter()
        .filter(|i| is_choice_type(i.get("runtimeType").and_then(Value::as_str).unwrap_or("")))
        .filter_map(|i| i.get("correctIndex").and_then(Value::as_i64))
        .collect();
    if positions.len() >= 3 && positions.iter().all(|&p| p == positions[0]) {
        findings.push(PedagogyFinding::warning(
            "answer_position",
            format!("Lesson {lesson_id} puts every choice answer at index {}", positions[0]),
        ));
    }

    let rules = level_rule(level);
    let introduced_ids: HashSet<&str> = items
        .iter()
        .filter(|i| i.get("runtimeType").and_then(Value::as_str) == Some("showWord"))
        .filter_map(|i| i.get("wordId").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .collect();
    if template == "intro" && introduced_ids.len() > rules.max_new_words {
        findings.push(PedagogyFinding::warning(
            "level_word_budget",
            format!(
                "Lesson {lesson_id} introduces {} words; {level} target maximum is {}",
                introduced_ids.len(),
                rules.max_new_words
            ),
        ));
    }
    for item in &items {
        if item.get("runtimeType").and_then(Value::as_str) != Some("translateSentence") {
            continue;
        }
        let expected = item.get("expected").and_then(Value::as_str).unwrap_or("");
        if expected.split_whitespace().count() > rules.sentence_words {
            let iid = item.get("id").and_then(Value::as_str).unwrap_or("<unknown>");
            findings.push(PedagogyFinding::warning(
                "level_sentence_length",
                format!(
                    "Translation {iid} exceeds the {level} sentence guide of {} words",
                    rules.sentence_words
                ),
            ));
        }
    }

    findings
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

/// Distractor quality rules block mirroring `tool/gui/src/backend/ai_pedagogy.py:distractor_rules_block`.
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
