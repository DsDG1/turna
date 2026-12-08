//! Pure-Rust answer grading and read-aloud scoring.
//!
//! Mirrors `tool/gui/src/backend/answer_grading.py` and the Flutter app's
//! `lib/core/turkish_text.dart`, `course_answer.dart`, `read_aloud_scoring.dart`.

use serde_json::Value;

pub const K_READ_ALOUD_PASS_RATIO: f64 = 0.6;

fn is_ignored_punctuation(ch: char) -> bool {
    matches!(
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
    )
}

fn number_to_turkish_word(s: &str) -> Option<&'static str> {
    match s {
        "0" => Some("sıfır"),
        "1" => Some("bir"),
        "2" => Some("iki"),
        "3" => Some("üç"),
        "4" => Some("dört"),
        "5" => Some("beş"),
        "6" => Some("altı"),
        "7" => Some("yedi"),
        "8" => Some("sekiz"),
        "9" => Some("dokuz"),
        "10" => Some("on"),
        _ => None,
    }
}

/// Turkish-aware folding for symmetric answer grading:
/// - strips combining diacritical marks (U+0300..=U+036F)
/// - folds `İ`, `I`, `ı` to plain `i`
/// - folds circumflex vowels `â/Â` -> `a`, `î/Î` -> `i`, `û/Û` -> `u`
/// - lowercases the result
pub fn fold_turkish(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        let code = ch as u32;
        if (0x0300..=0x036F).contains(&code) {
            continue;
        }
        match code {
            0x0130 | 0x0049 | 0x0131 => out.push('i'),
            0x00C2 | 0x00E2 => out.push('a'),
            0x00CE | 0x00EE => out.push('i'),
            0x00DB | 0x00FB => out.push('u'),
            _ => {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

/// Normalize a typed answer for grading (mirrors `normalizeCourseAnswer`).
pub fn normalize_course_answer(value: &str) -> String {
    let folded = fold_turkish(value.trim());
    let mut out = String::with_capacity(folded.len());
    let mut pending_space = false;
    for ch in folded.chars() {
        if is_ignored_punctuation(ch) {
            continue;
        }
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
        }
        out.push(ch);
        pending_space = false;
    }
    out
}

/// Return true when `user_input` matches `canonical` or any accepted alternative.
pub fn matches_course_answer<S: AsRef<str>>(
    user_input: &str,
    canonical: &str,
    accepted_answers: &[S],
) -> bool {
    let normalized = normalize_course_answer(user_input);
    if normalized.is_empty() {
        return false;
    }
    if normalize_course_answer(canonical) == normalized {
        return true;
    }
    accepted_answers.iter().any(|ans| {
        let s = ans.as_ref();
        !s.is_empty() && normalize_course_answer(s) == normalized
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadAloudWordOutcome {
    pub word: String,
    pub matched: bool,
    pub heard: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadAloudScore {
    pub ratio: f64,
    pub passed: bool,
    pub words: Vec<ReadAloudWordOutcome>,
}

struct ReadAloudToken {
    raw: String,
    folded: String,
}

fn is_word_rune(ch: char) -> bool {
    let c = ch as u32;
    (0x0041..=0x005A).contains(&c)
        || (0x0061..=0x007A).contains(&c)
        || (0x0030..=0x0039).contains(&c)
        || (0x00C0..=0x024F).contains(&c)
        || (0x1E00..=0x1EFF).contains(&c)
        || c == 0x0027
        || c == 0x2019
}

fn normalize_folded_token(token: &str) -> String {
    fold_turkish(token).replace(['\'', '’'], "")
}

fn tokenize_read_aloud(text: &str) -> Vec<ReadAloudToken> {
    let cleaned: String = text
        .chars()
        .map(|ch| if is_word_rune(ch) { ch } else { ' ' })
        .collect();
    cleaned
        .split_whitespace()
        .filter(|w| !w.is_empty())
        .map(|w| ReadAloudToken {
            raw: w.to_string(),
            folded: normalize_folded_token(w),
        })
        .collect()
}

fn edit_distance_at_most_1(a: &str, b: &str) -> bool {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len().abs_diff(bc.len()) > 1 {
        return false;
    }
    let (mut i, mut j, mut edits) = (0usize, 0usize, 0usize);
    while i < ac.len() && j < bc.len() {
        if ac[i] == bc[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        if ac.len() == bc.len() {
            i += 1;
            j += 1;
        } else if ac.len() < bc.len() {
            j += 1;
        } else {
            i += 1;
        }
    }
    edits += (ac.len() - i) + (bc.len() - j);
    edits <= 1
}

/// Fuzzy word-level equality mirroring `matchesWord` in `read_aloud_scoring.dart`.
pub fn matches_read_aloud_word(reference: &str, heard: &str) -> bool {
    if reference == heard {
        return true;
    }
    if number_to_turkish_word(reference).is_some_and(|w| fold_turkish(w) == heard)
        || number_to_turkish_word(heard).is_some_and(|w| fold_turkish(w) == reference)
    {
        return true;
    }
    let r_len = reference.chars().count();
    let h_len = heard.chars().count();
    if r_len < 4 || h_len < 4 {
        return false;
    }
    let (short, long, short_len) = if r_len <= h_len {
        (reference, heard, r_len)
    } else {
        (heard, reference, h_len)
    };
    if short_len >= 4 && long.starts_with(short) {
        return true;
    }
    edit_distance_at_most_1(reference, heard)
}

/// Score a read-aloud transcript against reference text using LCS alignment.
pub fn score_read_aloud(reference: &str, transcript: &str) -> ReadAloudScore {
    let ref_words = tokenize_read_aloud(reference);
    let heard_words = tokenize_read_aloud(transcript);
    let n = ref_words.len();
    let m = heard_words.len();

    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip = dp[i + 1][j].max(dp[i][j + 1]);
            let pair = if matches_read_aloud_word(&ref_words[i].folded, &heard_words[j].folded) {
                1 + dp[i + 1][j + 1]
            } else {
                0
            };
            dp[i][j] = pair.max(skip);
        }
    }

    let mut outcomes = Vec::with_capacity(n);
    let (mut i, mut j) = (0usize, 0usize);
    while i < n {
        if j < m
            && matches_read_aloud_word(&ref_words[i].folded, &heard_words[j].folded)
            && 1 + dp[i + 1][j + 1] == dp[i][j]
        {
            outcomes.push(ReadAloudWordOutcome {
                word: ref_words[i].raw.clone(),
                matched: true,
                heard: Some(heard_words[j].raw.clone()),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] == dp[i][j] {
            outcomes.push(ReadAloudWordOutcome {
                word: ref_words[i].raw.clone(),
                matched: false,
                heard: None,
            });
            i += 1;
        } else {
            j += 1;
        }
    }

    let matched_count = outcomes.iter().filter(|w| w.matched).count();
    let ratio = if n == 0 {
        1.0
    } else {
        matched_count as f64 / n as f64
    };
    ReadAloudScore {
        ratio,
        passed: ratio >= K_READ_ALOUD_PASS_RATIO,
        words: outcomes,
    }
}

/// Extract string array from a JSON object field (e.g. `acceptedAnswers`).
pub fn extract_str_list(item: &Value, key: &str) -> Vec<String> {
    item.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}
