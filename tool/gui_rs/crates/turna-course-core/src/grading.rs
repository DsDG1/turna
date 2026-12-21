//! Pure-Rust answer grading and read-aloud scoring.
//!
//! Mirrors the retired Python editor and the Flutter app's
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

fn number_to_folded_turkish_word(s: &str) -> Option<&'static str> {
    match s {
        "0" => Some("sifir"),
        "1" => Some("bir"),
        "2" => Some("iki"),
        "3" => Some("üç"),
        "4" => Some("dört"),
        "5" => Some("beş"),
        "6" => Some("alti"),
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
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if is_word_rune(ch) {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            let w = &text[s..idx];
            tokens.push(ReadAloudToken {
                raw: w.to_string(),
                folded: normalize_folded_token(w),
            });
        }
    }
    if let Some(s) = start {
        let w = &text[s..];
        tokens.push(ReadAloudToken {
            raw: w.to_string(),
            folded: normalize_folded_token(w),
        });
    }
    tokens
}

fn edit_distance_at_most_1(a: &str, b: &str) -> bool {
    let mut ac = a.chars();
    let mut bc = b.chars();
    loop {
        match (ac.clone().next(), bc.clone().next()) {
            (None, None) => return true,
            (Some(ca), Some(cb)) if ca == cb => {
                ac.next();
                bc.next();
            }
            _ => {
                let mut a_sub = ac.clone();
                let mut b_sub = bc.clone();
                if a_sub.next().is_some()
                    && b_sub.next().is_some()
                    && a_sub.as_str() == b_sub.as_str()
                {
                    return true;
                }
                let mut b_del = bc.clone();
                if b_del.next().is_some() && ac.as_str() == b_del.as_str() {
                    return true;
                }
                let mut a_del = ac;
                if a_del.next().is_some() && a_del.as_str() == bc.as_str() {
                    return true;
                }
                return false;
            }
        }
    }
}

/// Fuzzy word-level equality mirroring `matchesWord` in `read_aloud_scoring.dart`.
pub fn matches_read_aloud_word(reference: &str, heard: &str) -> bool {
    if reference == heard {
        return true;
    }
    if number_to_folded_turkish_word(reference) == Some(heard)
        || number_to_folded_turkish_word(heard) == Some(reference)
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
    if r_len.abs_diff(h_len) > 1 {
        return false;
    }
    edit_distance_at_most_1(reference, heard)
}

/// Score a read-aloud transcript against reference text using LCS alignment.
pub fn score_read_aloud(reference: &str, transcript: &str) -> ReadAloudScore {
    let ref_words = tokenize_read_aloud(reference);
    let heard_words = tokenize_read_aloud(transcript);
    let n = ref_words.len();
    let m = heard_words.len();
    let stride = m + 1;

    let mut dp = vec![0usize; (n + 1) * stride];
    for i in (0..n).rev() {
        let row = i * stride;
        let next_row = (i + 1) * stride;
        for j in (0..m).rev() {
            let skip = dp[next_row + j].max(dp[row + j + 1]);
            let pair = if matches_read_aloud_word(&ref_words[i].folded, &heard_words[j].folded) {
                1 + dp[next_row + j + 1]
            } else {
                0
            };
            dp[row + j] = pair.max(skip);
        }
    }

    let mut outcomes = Vec::with_capacity(n);
    let (mut i, mut j) = (0usize, 0usize);
    while i < n {
        let cur = dp[i * stride + j];
        let next_row = (i + 1) * stride;
        if j < m
            && matches_read_aloud_word(&ref_words[i].folded, &heard_words[j].folded)
            && 1 + dp[next_row + j + 1] == cur
        {
            outcomes.push(ReadAloudWordOutcome {
                word: ref_words[i].raw.clone(),
                matched: true,
                heard: Some(heard_words[j].raw.clone()),
            });
            i += 1;
            j += 1;
        } else if dp[next_row + j] == cur {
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

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    fn next_range(&mut self, lo: usize, hi_inclusive: usize) -> usize {
        if hi_inclusive <= lo {
            return lo;
        }
        let span = (hi_inclusive - lo + 1) as u64;
        lo + (self.next_u64() % span) as usize
    }
}

/// Sample a subset of review-pool items according to `review_policy` using weighted sampling
/// without replacement keyed by `typeWeights` (ADR 0071, mirrors `answer_grading.py:sample_review_pool`).
pub fn sample_review_pool(
    items: &[Value],
    review_policy: Option<&Value>,
    seed: Option<u64>,
) -> Vec<Value> {
    if items.is_empty() {
        return Vec::new();
    }
    let Some(policy) = review_policy.and_then(Value::as_object) else {
        return items.to_vec();
    };

    let seed_val = seed.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(42)
    });
    let mut rng = SplitMix64::new(seed_val);

    let min_items = policy
        .get("minItems")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let max_items = policy
        .get("maxItems")
        .and_then(Value::as_u64)
        .unwrap_or(items.len() as u64)
        .max(min_items as u64) as usize;
    let target = items.len().min(rng.next_range(min_items, max_items));
    let raw_weights = policy.get("typeWeights").and_then(Value::as_object);

    let mut remaining: Vec<(usize, f64)> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let rt = item
                .get("runtimeType")
                .and_then(Value::as_str)
                .unwrap_or("");
            let w = raw_weights
                .and_then(|m| m.get(rt))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(1.0);
            (i, w)
        })
        .collect();
    let mut selected = Vec::with_capacity(target);

    for _ in 0..target {
        let total: f64 = remaining.iter().map(|(_, w)| *w).sum();
        let pos = if total <= 0.0 {
            rng.next_range(0, remaining.len().saturating_sub(1))
        } else {
            let pick = rng.next_f64() * total;
            let mut acc = 0.0;
            let mut chosen = remaining.len() - 1;
            for (cand_idx, (_, w)) in remaining.iter().enumerate() {
                acc += *w;
                if pick <= acc {
                    chosen = cand_idx;
                    break;
                }
            }
            chosen
        };
        let (orig_idx, _) = remaining.remove(pos);
        selected.push(items[orig_idx].clone());
    }

    selected
}
