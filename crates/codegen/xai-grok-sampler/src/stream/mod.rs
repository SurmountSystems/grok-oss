//! Layer-2 stream transforms: turn raw HTTP chunk streams into [`SamplingEvent`](crate::events::SamplingEvent) streams.
//!
//! Each backend has its own transform because the raw chunk types differ.
//! Dispatch lives in [`actor::request_task`](crate::actor::request_task), which reads `SamplerConfig.api_backend`.
//! It calls the matching `SamplingClient::conversation_stream*` method and hands the raw stream to the transform here.

pub mod chat_completions;
pub mod collect;
#[cfg(feature = "anthropic")]
pub mod messages;
pub mod responses;

pub use chat_completions::stream_chat_completions;
pub use collect::collect_response;
#[cfg(feature = "anthropic")]
pub use messages::stream_messages;
pub use responses::stream_responses;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::events::SamplingChannel;
use futures_util::Stream;
use futures_util::StreamExt;
use xai_grok_sampling_types::SamplingError;

/// Until the model makes progress, wait at most the headers / first-token
/// budget (default 120s), never the full post-token idle (default 300s).
///
/// Retry attempt 2 must use this same cap. Scaffolding SSE (reasoning
/// item added, keepalives) must not stretch the wait toward 11 minutes.
pub fn first_token_wait(idle_timeout: Duration) -> Duration {
    idle_timeout.min(crate::client::stream_headers_timeout())
}

/// After reasoning-only tokens, cap idle so a main L1 thinking stall
/// ends before sixteen minutes. Text and tool output keep the configured
/// inference idle (3600s in the session idle tests). Nested 10-minute
/// nudge and 15-minute kill for `subagent_sessions` stay in the pager.
pub const SILENT_REASONING_IDLE: Duration = Duration::from_secs(180);

pub fn silent_reasoning_idle(idle_timeout: Duration) -> Duration {
    idle_timeout.min(SILENT_REASONING_IDLE)
}

pub(crate) fn first_token_timeout_error(budget: Duration) -> SamplingError {
    SamplingError::EventStreamError(format!(
        "timed out waiting for the first token after {}",
        xai_tty_utils::format_human_duration(budget)
    ))
}

pub(crate) enum ChunkWait<T> {
    Item(T),
    Ended,
    FirstTokenTimeout,
    IdleTimeout,
}

/// First wait uses the first-token budget; later waits use idle timeout.
pub(crate) async fn next_or_timeout<S, T>(
    stream: &mut S,
    saw_progress: bool,
    first_token_deadline: Instant,
    idle_timeout: Duration,
) -> ChunkWait<T>
where
    S: Stream<Item = T> + Unpin,
{
    let wait = if saw_progress {
        idle_timeout
    } else {
        let left = first_token_deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return ChunkWait::FirstTokenTimeout;
        }
        left
    };
    match tokio::time::timeout(wait, stream.next()).await {
        Ok(Some(item)) => ChunkWait::Item(item),
        Ok(None) => ChunkWait::Ended,
        Err(_) if saw_progress => ChunkWait::IdleTimeout,
        Err(_) => ChunkWait::FirstTokenTimeout,
    }
}

#[cfg(test)]
mod first_token_wait_tests {
    use super::*;
    use std::time::Duration;

    /// Operator: Isolated Preview retry attempt 2 sat on
    /// `Retrying the model request (attempt 2): waiting for first token`
    /// for 11m27s. The first-token budget is the headers wait (120s),
    /// not the 300s idle and not eleven minutes.
    #[test]
    fn first_token_wait_is_headers_budget_not_eleven_minutes() {
        let chrome = "Retrying the model request (attempt 2): waiting for first token";
        assert!(
            chrome.contains("Retrying the model request"),
            "chrome must name the retry, got {chrome}"
        );
        assert!(
            chrome.contains("waiting for first token"),
            "chrome must name the first-token wait, got {chrome}"
        );
        let idle = Duration::from_secs(300);
        let budget = first_token_wait(idle);
        let headers = crate::client::stream_headers_timeout();
        assert_eq!(
            budget,
            idle.min(headers),
            "first-token wait is min(idle, headers budget), got {budget:?}"
        );
        assert!(
            budget < Duration::from_secs(11 * 60),
            "must not hang 11 minutes waiting for the first token, got {budget:?}"
        );
        assert!(
            budget <= idle,
            "must not wait longer than post-token idle before the first token, got {budget:?}"
        );
    }

    /// GitHub #360 treated a 15-minute reasoning-only idle as terminal.
    /// GitHub #372: silent mid-thinking idle is 180 seconds / 3 minutes.
    #[test]
    fn silent_reasoning_idle_caps_at_three_minutes() {
        let hour = Duration::from_secs(3600);
        let cap = silent_reasoning_idle(hour);
        assert_eq!(
            cap, SILENT_REASONING_IDLE,
            "a 3600s inference idle must not keep a reasoning-only stall open for an hour, got {cap:?}"
        );
        assert_eq!(
            SILENT_REASONING_IDLE,
            Duration::from_secs(180),
            "silent mid-thinking idle is 180s / 3 minutes (GitHub #372; GitHub #360 was 15 minutes), got {SILENT_REASONING_IDLE:?}"
        );
        let short = Duration::from_secs(30);
        assert_eq!(
            silent_reasoning_idle(short),
            short,
            "must not wait longer than the configured inference idle, got {:?}",
            silent_reasoning_idle(short)
        );
    }
}

// Client-side breaker for obvious looping sentences in a streaming
// assistant or thought buffer.
//
// Complements the server `x-grok-doom-loop-check` path, which only
// resamples confident *thinking* loops on the Responses API and treats
// visible-output loops as the operator's to judge. Chat Completions
// never reports those triggers. When the same short sentence (or a
// two-sentence cycle) repeats in the stream, this abort is Fatal: stop
// the turn instead of resampling and then accepting the loop as-is.
// A numbered list's periods split one checklist into many units, and a
// later smear is not byte-identical, so that unit streak resets. A long
// block that still sits inside the smear is the same streak, not a
// second breaker.

/// Tail inspected on each push. Long enough for three copies of a short
/// two-sentence cycle (the dest-encoder-skip loop is about 70 characters).
const WINDOW_CHARS: usize = 768;
/// Shortest phrase that can count as a loop unit.
const MIN_PHRASE_CHARS: usize = 24;
/// Consecutive copies of a short sentence that mean a loop.
/// GitHub #223: 4 then 5 was still a hair trigger on a nested L3 reviewer
/// restating a short PASS/FAIL verdict a few times. Eight still stops a
/// tight loop. Do not delete this breaker.
const MIN_SHORT_REPEATS: usize = 8;
/// Consecutive copies of a longer phrase (a two-sentence cycle).
const MIN_LONG_REPEATS: usize = 3;
/// Phrases this long use [`MIN_LONG_REPEATS`].
const LONG_PHRASE_CHARS: usize = 48;
/// Block that still counts when a smear drops words or pastes the list
/// onto itself. Distinct numbered steps share a shorter tail (the unique
/// step list's repeated clause is 43 characters) and must not stop.
const SMEAR_BLOCK_CHARS: usize = 64;
/// Reasoning-only blank-line paragraph window. Exact-repeat still uses [`WINDOW_CHARS`].
pub(crate) const REASONING_PARAGRAPH_WINDOW_BYTES: usize = 4096;
/// Lowercased single-word Jaccard. Adjacent PARA_1..PARA_6 pairs score
/// 0.41-0.71; unrelated adjacent pairs score 0.18-0.26; shared-opener
/// adjacent pairs score 0.14-0.15. 0.35 sits strictly between unrelated
/// prose (must not trip) and paraphrase pairs (must trip four-in-a-row).
const REASONING_PARAGRAPH_JACCARD: f64 = 0.35;
const REASONING_NEAR_DUP_PARAS: usize = 4;
/// Paragraphs shorter than this many alphanumeric words are not compared
/// and neither count nor reset the four-in-a-row run.
const MIN_REASONING_PARAGRAPH_WORDS: usize = 20;

/// Per-stream accumulator. Text and thought are scored separately so a
/// repeated heading in the answer cannot be blamed on a thought dump.
#[derive(Debug, Default)]
pub(crate) struct StreamRepetitionGuard {
    text: String,
    reasoning: String,
    narration: String,
    /// Last 4 KiB of reasoning, split on blank lines for near-duplicate paragraphs.
    reasoning_paragraphs: String,
}

impl StreamRepetitionGuard {
    pub(crate) fn append(&mut self, channel: SamplingChannel, delta: &str) {
        {
            let buf = self.buf_mut(channel);
            buf.push_str(delta);
            if buf.len() > WINDOW_CHARS * 2 {
                trim_to_last_bytes(buf, WINDOW_CHARS);
            }
        }
        if channel == SamplingChannel::Reasoning {
            self.reasoning_paragraphs.push_str(delta);
            if self.reasoning_paragraphs.len() > REASONING_PARAGRAPH_WINDOW_BYTES {
                trim_to_last_bytes(
                    &mut self.reasoning_paragraphs,
                    REASONING_PARAGRAPH_WINDOW_BYTES,
                );
            }
        }
    }

    pub(crate) fn is_looping(&self, channel: SamplingChannel) -> bool {
        if is_repetitive(self.buf(channel)) {
            return true;
        }
        // Paraphrased-paragraph Jaccard is reasoning-only. Do not put it in is_repetitive.
        channel == SamplingChannel::Reasoning
            && reasoning_paragraphs_near_duplicate(&self.reasoning_paragraphs)
    }

    pub(crate) fn error(&self, channel: SamplingChannel, chunk_index: u64) -> SamplingError {
        let channel_name = channel.as_str();
        let buf = self.buf(channel);
        let hit = detect_repetition(buf);
        let paragraph = if hit.is_none() && channel == SamplingChannel::Reasoning {
            reasoning_paragraph_dup(&self.reasoning_paragraphs)
        } else {
            None
        };
        append_repetition_stop_log(channel_name, chunk_index, buf, hit, paragraph);
        SamplingError::RepetitiveGeneration {
            channel: channel_name.to_string(),
            aborted_at_chunk: Some(chunk_index),
        }
    }

    fn buf(&self, channel: SamplingChannel) -> &str {
        match channel {
            SamplingChannel::Text => &self.text,
            SamplingChannel::Reasoning => &self.reasoning,
            SamplingChannel::Narration => &self.narration,
        }
    }

    fn buf_mut(&mut self, channel: SamplingChannel) -> &mut String {
        match channel {
            SamplingChannel::Text => &mut self.text,
            SamplingChannel::Reasoning => &mut self.reasoning,
            SamplingChannel::Narration => &mut self.narration,
        }
    }
}

fn trim_to_last_bytes(buf: &mut String, keep: usize) {
    if buf.len() <= keep {
        return;
    }
    let mut start = buf.len() - keep;
    while start > 0 && !buf.is_char_boundary(start) {
        start -= 1;
    }
    buf.replace_range(..start, "");
}

fn normalize_words(paragraph: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    for ch in paragraph.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                cur.push(lower);
            }
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn word_unigrams(paragraph: &str) -> HashSet<String> {
    normalize_words(paragraph).into_iter().collect()
}

#[cfg(test)]
fn word_trigrams(paragraph: &str) -> HashSet<String> {
    let words = normalize_words(paragraph);
    if words.len() < 3 {
        return HashSet::new();
    }
    let mut set = HashSet::with_capacity(words.len() - 2);
    for triple in words.windows(3) {
        let Some((a, rest)) = triple.split_first() else {
            continue;
        };
        let Some((b, rest)) = rest.split_first() else {
            continue;
        };
        let Some((c, _)) = rest.split_first() else {
            continue;
        };
        set.insert(format!("{a}\0{b}\0{c}"));
    }
    set
}

fn jaccard_shingles(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        return 0.0;
    }
    inter as f64 / union as f64
}

#[derive(Debug, Clone, Copy)]
struct ReasoningParagraphDup {
    paragraph_count: usize,
    highest_similarity: f64,
}

fn reasoning_paragraphs_near_duplicate(text: &str) -> bool {
    reasoning_paragraph_dup(text).is_some()
}

fn reasoning_paragraph_dup(text: &str) -> Option<ReasoningParagraphDup> {
    let paras: Vec<&str> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty() && normalize_words(p).len() >= MIN_REASONING_PARAGRAPH_WORDS)
        .collect();
    if paras.len() < REASONING_NEAR_DUP_PARAS {
        return None;
    }
    let unigrams: Vec<HashSet<String>> = paras.iter().copied().map(word_unigrams).collect();
    let mut streak = 1usize;
    let mut highest = 0.0f64;
    for pair in unigrams.windows(2) {
        let Some((prev, rest)) = pair.split_first() else {
            continue;
        };
        let Some((next, _)) = rest.split_first() else {
            continue;
        };
        let score = jaccard_shingles(prev, next);
        if score > highest {
            highest = score;
        }
        if score >= REASONING_PARAGRAPH_JACCARD {
            streak += 1;
            if streak >= REASONING_NEAR_DUP_PARAS {
                return Some(ReasoningParagraphDup {
                    paragraph_count: paras.len(),
                    highest_similarity: highest,
                });
            }
        } else {
            streak = 1;
        }
    }
    None
}

/// Structured match from [`detect_repetition`]. Offsets are bytes in
/// the inspected tail window.
#[derive(Debug, Clone)]
pub(crate) struct RepetitionHit {
    rule: &'static str,
    matched: String,
    repeat_count: usize,
    threshold: usize,
    byte_offsets: Vec<usize>,
    tail_window: String,
}

/// True when `text` ends in an obvious looping sentence, a two-sentence
/// cycle, or a long block that still repeats after a smear.
pub(crate) fn is_repetitive(text: &str) -> bool {
    detect_repetition(text).is_some()
}

/// Same gates as [`is_repetitive`], with the rule that fired.
pub(crate) fn detect_repetition(text: &str) -> Option<RepetitionHit> {
    if let Some(hit) = identical_character_run_hit_256(text) {
        return Some(hit);
    }
    let tail = tail_window(text);
    if tail.len() < MIN_PHRASE_CHARS * MIN_LONG_REPEATS {
        return None;
    }
    if let Some(hit) = trailing_units_hit(split_sentences(tail), tail, "trailing_sentence_repeat") {
        return Some(hit);
    }
    if let Some(hit) = trailing_units_hit(split_nonempty_lines(tail), tail, "trailing_line_repeat")
    {
        return Some(hit);
    }
    smear_block_hit(tail)
}

fn tail_window(s: &str) -> &str {
    if s.len() <= WINDOW_CHARS {
        return s;
    }
    let mut start = s.len() - WINDOW_CHARS;
    while start > 0 && !s.is_char_boundary(start) {
        start -= 1;
    }
    &s[start..]
}

/// Same failure as `bytes[index]` when `index` is past `bytes`.
fn byte_at(bytes: &[u8], index: usize) -> u8 {
    bytes.get(index).copied().expect("index out of bounds")
}

/// Same failure as `units[index]` when `index` is past `units`.
fn unit_at<'a>(units: &[&'a str], index: usize) -> &'a str {
    units.get(index).copied().expect("index out of bounds")
}

fn unit_offsets_in(tail: &str, units: &[&str]) -> Vec<usize> {
    let mut from = 0usize;
    let mut out = Vec::new();
    if tail.is_empty() {
        return out;
    }
    for unit in units {
        if unit.is_empty() {
            continue;
        }
        let Some(rel) = tail.get(from..).and_then(|rest| rest.find(unit)) else {
            continue;
        };
        let pos = from + rel;
        out.push(pos);
        from = pos + unit.len();
        if from >= tail.len() {
            break;
        }
    }
    out
}

fn split_sentences(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(byte_at(bytes, i), b'.' | b'?' | b'!') {
            let next = i + 1;
            if next == bytes.len() || byte_at(bytes, next).is_ascii_whitespace() {
                let mut end = next;
                while end < bytes.len() && byte_at(bytes, end).is_ascii_whitespace() {
                    end += 1;
                }
                let piece = s[start..end].trim();
                if !piece.is_empty() {
                    out.push(piece);
                }
                start = end;
                i = end;
                continue;
            }
        }
        i += 1;
        while i < bytes.len() && !s.is_char_boundary(i) {
            i += 1;
        }
    }
    let rest = s[start..].trim();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

fn split_nonempty_lines(s: &str) -> Vec<&str> {
    s.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

#[cfg(test)]
fn trailing_units_loop(units: Vec<&str>) -> bool {
    trailing_units_hit(units, "", "trailing_sentence_repeat").is_some()
}

fn trailing_units_hit(
    units: Vec<&str>,
    tail: &str,
    identical_rule: &'static str,
) -> Option<RepetitionHit> {
    if units.is_empty() {
        return None;
    }
    let last = unit_at(&units, units.len() - 1);
    if is_loop_phrase(last) {
        let mut k = 1usize;
        for unit in units.iter().rev().skip(1) {
            if *unit == last {
                k += 1;
            } else {
                break;
            }
        }
        let min_k = if last.len() >= LONG_PHRASE_CHARS {
            MIN_LONG_REPEATS
        } else {
            MIN_SHORT_REPEATS
        };
        if k >= min_k {
            let start = units.len() - k;
            return Some(RepetitionHit {
                rule: identical_rule,
                matched: last.to_string(),
                repeat_count: k,
                threshold: min_k,
                byte_offsets: unit_offsets_in(tail, units.get(start..).unwrap_or(&[])),
                tail_window: tail.to_string(),
            });
        }
    }
    if units.len() < MIN_LONG_REPEATS * 2 {
        return None;
    }
    let a = unit_at(&units, units.len() - 2);
    let b = unit_at(&units, units.len() - 1);
    if a == b {
        return None;
    }
    if !is_loop_phrase(a) || b.len() < MIN_PHRASE_CHARS / 2 {
        return None;
    }
    if a.len() + b.len() < LONG_PHRASE_CHARS {
        return None;
    }
    let mut cycles = 1usize;
    let mut i = units.len() - 2;
    while i >= 2 {
        if unit_at(&units, i - 2) == a && unit_at(&units, i - 1) == b {
            cycles += 1;
            i -= 2;
        } else {
            break;
        }
    }
    if cycles >= MIN_LONG_REPEATS {
        let start = units.len() - cycles * 2;
        return Some(RepetitionHit {
            rule: "two_unit_cycle",
            matched: format!("{a} {b}"),
            repeat_count: cycles,
            threshold: MIN_LONG_REPEATS,
            byte_offsets: unit_offsets_in(tail, units.get(start..).unwrap_or(&[])),
            tail_window: tail.to_string(),
        });
    }
    // A 3- or 4-line cycle smears inside one line. Compare trimmed text
    // with collapsed whitespace, drop a leading "L3." or "N." marker, and
    // split on " N. ". The same step is equal text, or a shorter smear that
    // is still a prefix of that step. A shared opening whose tails diverge
    // is a different sentence, not a repeat.
    let step_pieces = |unit: &str| -> Vec<String> {
        let mut collapsed = String::new();
        let mut prev_space = false;
        for ch in unit.trim().chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    collapsed.push(' ');
                    prev_space = true;
                }
            } else {
                collapsed.push(ch);
                prev_space = false;
            }
        }
        let mut body = collapsed.as_str();
        if let Some(after) = body.strip_prefix("L3.") {
            body = after.trim_start();
        } else {
            let raw = body.as_bytes();
            let mut k = 0;
            while k < raw.len() && byte_at(raw, k).is_ascii_digit() {
                k += 1;
            }
            if k > 0 && k < raw.len() && byte_at(raw, k) == b'.' {
                body = body[k + 1..].trim_start();
            }
        }
        let normalized = body.to_string();
        let bytes = normalized.as_bytes();
        let mut pieces = Vec::new();
        let mut start = 0usize;
        let mut at = 0usize;
        while at < bytes.len() {
            if byte_at(bytes, at) == b' ' {
                let mut end_num = at + 1;
                while end_num < bytes.len() && byte_at(bytes, end_num).is_ascii_digit() {
                    end_num += 1;
                }
                if end_num > at + 1
                    && end_num + 1 < bytes.len()
                    && byte_at(bytes, end_num) == b'.'
                    && byte_at(bytes, end_num + 1) == b' '
                {
                    let piece = normalized[start..at].trim();
                    if !piece.is_empty() {
                        pieces.push(piece.to_string());
                    }
                    start = end_num + 2;
                    at = start;
                    continue;
                }
            }
            at += 1;
        }
        let rest = normalized[start..].trim();
        if !rest.is_empty() {
            pieces.push(rest.to_string());
        }
        pieces
    };
    let same_step = |left: &str, right: &str| -> bool {
        if left == right {
            return true;
        }
        let left_n = left.chars().count();
        let right_n = right.chars().count();
        let (short, long, short_n, long_n) = if left_n <= right_n {
            (left, right, left_n, right_n)
        } else {
            (right, left, right_n, left_n)
        };
        // Both sides are long enough to be a step. Keep a truncated smear
        // (one side is a prefix of the other). Do not treat a shared
        // opening as the same sentence when the tails diverge.
        if short_n >= 24 {
            return long.starts_with(short);
        }
        if long_n < 24 {
            return false;
        }
        short_n >= 20 && long.starts_with(short)
    };
    let same_unit = |left: &str, right: &str| -> bool {
        let left_pieces = step_pieces(left);
        let right_pieces = step_pieces(right);
        !left_pieces.is_empty()
            && left_pieces.len() == right_pieces.len()
            && left_pieces
                .iter()
                .zip(right_pieces.iter())
                .all(|(left_piece, right_piece)| same_step(left_piece, right_piece))
    };
    for period in [3usize, 4] {
        let need = period * MIN_LONG_REPEATS;
        if units.len() < need {
            continue;
        }
        let start = units.len() - need;
        let mut matched = true;
        for offset in 0..period {
            let base = unit_at(&units, start + offset);
            for rep in 1..MIN_LONG_REPEATS {
                if !same_unit(base, unit_at(&units, start + rep * period + offset)) {
                    matched = false;
                    break;
                }
            }
            if !matched {
                break;
            }
        }
        if matched {
            let period_units = match units.get(start..start + need) {
                Some(slice) => slice,
                None => continue,
            };
            return Some(RepetitionHit {
                rule: "period_3_4_cycle",
                matched: period_units.join(" "),
                repeat_count: MIN_LONG_REPEATS,
                threshold: MIN_LONG_REPEATS,
                byte_offsets: unit_offsets_in(tail, period_units),
                tail_window: tail.to_string(),
            });
        }
    }
    None
}

fn is_loop_phrase(unit: &str) -> bool {
    unit.len() >= MIN_PHRASE_CHARS && unit.contains(char::is_whitespace)
}

fn identical_character_run_hit_256(text: &str) -> Option<RepetitionHit> {
    // The counter is a u8. The 256th identical character stops, and it never wraps.
    let mut run: u8 = 0;
    let mut prev: Option<char> = None;
    let mut run_start = 0usize;
    let mut byte_at_char = 0usize;
    for ch in text.chars() {
        if prev == Some(ch) {
            if run == 255 {
                let scored = tail_window(text);
                let tail_at = text.len() - scored.len();
                let byte_offsets = if run_start >= tail_at {
                    vec![run_start - tail_at]
                } else {
                    Vec::new()
                };
                return Some(RepetitionHit {
                    rule: "identical_char_run_256",
                    matched: ch.to_string(),
                    repeat_count: 256,
                    threshold: 256,
                    byte_offsets,
                    tail_window: scored.to_string(),
                });
            }
            run += 1;
        } else {
            prev = Some(ch);
            run = 1;
            run_start = byte_at_char;
        }
        byte_at_char += ch.len_utf8();
    }
    None
}

fn append_repetition_stop_log(
    channel: &str,
    chunk_index: u64,
    buf: &str,
    hit: Option<RepetitionHit>,
    paragraph: Option<ReasoningParagraphDup>,
) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let dir = std::path::Path::new(&home).join(".agents").join("logs");
    let path = dir.join("repetition-stops.log");
    let _ = std::fs::create_dir_all(&dir);
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    let timestamp = jiff::Timestamp::now().to_string();
    let rec = if let Some(paragraph) = paragraph {
        serde_json::json!({
            "timestamp": timestamp,
            "channel": channel,
            "chunk_index": chunk_index,
            "rule": "reasoning_paragraph_near_duplicate",
            "paragraph_count": paragraph.paragraph_count,
            "highest_similarity": paragraph.highest_similarity,
            "buf_len": buf.len(),
            "tail_window": tail_window(buf),
        })
    } else {
        match hit {
            Some(hit) => serde_json::json!({
                "timestamp": timestamp,
                "channel": channel,
                "chunk_index": chunk_index,
                "rule": hit.rule,
                "matched": hit.matched,
                "repeat_count": hit.repeat_count,
                "threshold": hit.threshold,
                "byte_offsets": hit.byte_offsets,
                "buf_len": buf.len(),
                "tail_window": hit.tail_window,
            }),
            None => serde_json::json!({
                "timestamp": timestamp,
                "channel": channel,
                "chunk_index": chunk_index,
                "buf_len": buf.len(),
                "tail_window": tail_window(buf),
            }),
        }
    };
    if let Ok(mut bytes) = serde_json::to_vec(&rec) {
        bytes.push(b'\n');
        let _ = std::io::Write::write_all(&mut file, &bytes);
    }
}

fn smear_block_is_mostly_spaces(block: &str) -> bool {
    // A short run of padding spaces is a fixed-width table, not a smear.
    // A block that is more than half spaces is not a smear either.
    let mut spaces = 0usize;
    let mut total = 0usize;
    let mut run: u8 = 0;
    let mut longest: u8 = 0;
    for ch in block.chars() {
        total += 1;
        if ch == ' ' {
            spaces += 1;
            run = run.saturating_add(1);
            if run > longest {
                longest = run;
            }
        } else {
            run = 0;
        }
    }
    total > 0 && (spaces * 2 > total || longest >= 3)
}

#[cfg(test)]
fn repeated_block_survives_smear(tail: &str) -> bool {
    smear_block_hit(tail).is_some()
}

fn smear_block_hit(tail: &str) -> Option<RepetitionHit> {
    if tail.len() < SMEAR_BLOCK_CHARS * MIN_LONG_REPEATS {
        return None;
    }
    let mut starts: HashMap<&str, Vec<usize>> = HashMap::new();
    let n = tail.len();
    let mut i = 0;
    while i + SMEAR_BLOCK_CHARS <= n {
        if tail.is_char_boundary(i) && tail.is_char_boundary(i + SMEAR_BLOCK_CHARS) {
            let window = &tail[i..i + SMEAR_BLOCK_CHARS];
            // A `|` is a markdown table row. Shared cells are not a smeared sentence.
            if window.contains(char::is_whitespace)
                && !window.contains('|')
                && !smear_block_is_mostly_spaces(window)
            {
                starts.entry(window).or_default().push(i);
            }
        }
        i += 1;
    }
    let mut windows: Vec<(&str, Vec<usize>)> = starts.into_iter().collect();
    windows.sort_by_key(|(_, at)| at.first().copied().unwrap_or(usize::MAX));
    for (window, at) in windows {
        let mut offsets = Vec::new();
        let mut last: Option<usize> = None;
        for pos in at {
            let far = match last {
                Some(prev) => pos >= prev + SMEAR_BLOCK_CHARS,
                None => true,
            };
            if far {
                offsets.push(pos);
                last = Some(pos);
            }
        }
        if offsets.len() >= MIN_LONG_REPEATS {
            return Some(RepetitionHit {
                rule: "smear_block",
                matched: window.to_string(),
                repeat_count: offsets.len(),
                threshold: MIN_LONG_REPEATS,
                byte_offsets: offsets,
                tail_window: tail.to_string(),
            });
        }
    }
    None
}

/// Operator screenshot 2026-09-20 Isolated Preview: the stream looped this
/// pair until cancel at 19m18s. GitHub #133. Named tests must reference this
/// const so quality `-D warnings` does not fail on unused.
#[cfg(test)]
pub(crate) const DEST_ENCODER_SKIP_LOOP: &str =
    "Spawn dests of dest encoder skip. I'll spawn dests of dest encoder skip.";

#[cfg(test)]
mod dest_encoder_skip_repetition_tests {
    use super::*;
    use crate::events::SamplingChannel;
    use std::sync::Mutex;
    use xai_grok_sampling_types::REPETITIVE_GENERATION_USER_MESSAGE;
    use xai_grok_sampling_types::SamplingError;
    use xai_grok_test_support::EnvGuard;

    /// Surmount fork of SpaceXAI stream handling. Upstream server
    /// `x-grok-doom-loop-check` resamples confident *thinking* loops on
    /// Responses and leaves visible-output loops for the operator to
    /// cancel. Isolated Preview Chat Completions never reports those
    /// triggers, so this client `StreamRepetitionGuard` is Fatal
    /// (`SamplingError::RepetitiveGeneration`, not retried). Do not add a
    /// second breaker. Upstream server resample stays
    /// `[doom_loop_recovery]`.
    #[test]
    fn dest_encoder_skip_loop_is_repetitive() {
        assert_eq!(
            DEST_ENCODER_SKIP_LOOP,
            "Spawn dests of dest encoder skip. I'll spawn dests of dest encoder skip."
        );
        let one = format!("{DEST_ENCODER_SKIP_LOOP} ");
        assert!(
            !is_repetitive(&one.repeat(2)),
            "two copies of the dest-encoder-skip pair must not stop ordinary restatement"
        );
        let looping = one.repeat(3);
        assert!(
            is_repetitive(&looping),
            "three copies of `{DEST_ENCODER_SKIP_LOOP}` must count as a loop"
        );
        assert!(
            REPETITIVE_GENERATION_USER_MESSAGE.contains("repeating the same sentence"),
            "user-facing stop must name repeating sentence, got {REPETITIVE_GENERATION_USER_MESSAGE}"
        );
    }

    #[test]
    fn dest_encoder_skip_single_sentence_at_min_short_repeats_is_repetitive() {
        let (first, _) = DEST_ENCODER_SKIP_LOOP
            .split_once(". ")
            .expect("fixture is two sentences");
        let sentence = format!("{first}. ");
        assert!(!is_repetitive(&sentence.repeat(4)));
        assert!(is_repetitive(&sentence.repeat(MIN_SHORT_REPEATS)));
    }

    #[test]
    fn ordinary_word_repetition_does_not_stop() {
        assert!(!is_repetitive("the the the the the the the the"));
    }

    #[test]
    fn legitimate_list_does_not_stop() {
        let list = (0..8)
            .map(|i| format!("Step {i}: skip the dest encoder for this unique item."))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!is_repetitive(&list));
    }

    #[test]
    fn thought_line_loop_is_repetitive() {
        let line = format!("{DEST_ENCODER_SKIP_LOOP}\n");
        assert!(is_repetitive(&line.repeat(3)));
    }

    /// Operator screenshot Fri Sep 25, 2026, 12:58 PM. Thinking stayed on
    /// this sentence for 12 minutes 36 seconds, then the copies smeared.
    /// Words dropped, and the same list was concatenated onto itself.
    /// The scored tail is that smear, not three byte-identical copies, so
    /// a streak that resets on the smear does not stop the turn. Same
    /// `StreamRepetitionGuard` and `RepetitiveGeneration` stop.
    #[test]
    fn repeated_needle_update_sentence_and_smear_stops_the_turn() {
        const SENTENCE: &str = "Let me start with the needle updates: 1. Update the needles and shape checks 2. Update the header comment 3. Update the imports section 4. Update the fuel comment";
        const SMEAR: &str = "Let me start with the needle 1. Update the needles and shape checks 2. Update the header comment 3. Update the imports section 4. Update the fuel comment";
        const CONCAT: &str = "Let me start with the needle 1. Update the needles and shape checks 2. Update the header comment 3. Update the imports section 4. Update the 1. Update the needles and shape checks 2. Update the header comment 3. Update the imports section 4. Update the fuel comment";
        assert_eq!(
            SENTENCE,
            "Let me start with the needle updates: 1. Update the needles and shape checks 2. Update the header comment 3. Update the imports section 4. Update the fuel comment"
        );
        assert!(
            SMEAR.starts_with("Let me start with the needle 1. Update the needles"),
            "smear must drop words from the needle-update sentence"
        );
        assert!(
            CONCAT.contains(
                "4. Update the 1. Update the needles and shape checks 2. Update the header comment 3. Update the imports section 4. Update the fuel comment"
            ),
            "concatenation must paste the list onto itself"
        );

        let mut restatement = StreamRepetitionGuard::default();
        restatement.append(SamplingChannel::Reasoning, SENTENCE);
        restatement.append(SamplingChannel::Reasoning, " ");
        restatement.append(SamplingChannel::Reasoning, SENTENCE);
        assert!(
            !restatement.is_looping(SamplingChannel::Reasoning),
            "two copies of the needle-update sentence must not stop an ordinary restatement"
        );

        let mut stream = String::new();
        for _ in 0..4 {
            stream.push_str(SENTENCE);
            stream.push(' ');
        }
        for _ in 0..6 {
            stream.push_str(SMEAR);
            stream.push(' ');
            stream.push_str(CONCAT);
            stream.push(' ');
        }
        assert!(
            stream.len() > WINDOW_CHARS,
            "fixture must be longer than the breaker window"
        );
        let tail_at = stream.len() - WINDOW_CHARS;
        assert!(
            stream.is_char_boundary(tail_at),
            "window cut must be a char boundary"
        );
        let tail = &stream[tail_at..];
        assert!(
            !tail.contains("needle updates:"),
            "scored tail must be the smear, so a byte-identical sentence streak has reset"
        );
        assert!(
            tail.contains("Let me start with the needle 1. Update the needles"),
            "scored tail must still be this needle-update loop"
        );

        let mut guard = StreamRepetitionGuard::default();
        for chunk in stream.split_inclusive(' ') {
            guard.append(SamplingChannel::Reasoning, chunk);
        }
        assert!(
            guard.is_looping(SamplingChannel::Reasoning),
            "needle-update sentence plus smears must stop the turn"
        );
        match guard.error(SamplingChannel::Reasoning, 1) {
            SamplingError::RepetitiveGeneration {
                channel,
                aborted_at_chunk,
            } => {
                assert_eq!(channel, SamplingChannel::Reasoning.as_str());
                assert_eq!(aborted_at_chunk, Some(1));
                assert!(
                    REPETITIVE_GENERATION_USER_MESSAGE.contains("repeating the same sentence"),
                    "user-facing stop must name repeating sentence, got {REPETITIVE_GENERATION_USER_MESSAGE}"
                );
            }
            other => panic!("expected RepetitiveGeneration, got {other:?}"),
        }
    }

    /// Operator screenshot Sat Sep 26, 2026, 6:13 AM. Thinking stayed on
    /// this four-line list for 35 minutes 42 seconds, then the copies
    /// smeared. Each line is shorter than the 64-character smear block.
    /// The second line glues "hardening in AG" onto "3. Implement skill".
    /// Same `StreamRepetitionGuard` and `RepetitiveGeneration` stop. One
    /// pass of these different lines must not stop.
    #[test]
    fn repeated_four_line_hardening_list_and_smear_stops_the_turn() {
        const L1: &str = "L3. L1 interactions hardening in AGENTS.md";
        const L2: &str = "L3. Plan approval hardening in AGENTS.md";
        const L3LINE: &str = "L3. Implement skill hardening in AGENTS.md";
        const L4: &str = "L3. Compact pin hardening in host AGENTS.md";
        const CYCLE0: &str = "L3. Plan approval hardening in AGENTS.md 3. Implement skill hardening in AGENTS.md 4. Compact pin hardening in host AGENTS.md";
        const CYCLE1: &str = "L3. Plan approval hardening in AG 3. Implement skill hardening in AGENTS.md 4. Compact pin hardening in host AGENTS.md";
        // Cycle 2 smears the glue prefix and the copied tail. A single
        // prefix edit leaves "3. Implement..." and the following two lines
        // as a third 64-character copy. Extra spaces collapse back to the
        // same steps. L1, the implement line, and the compact line stay.
        const CYCLE2: &str = "L3.  Plan  approval  hardenin  3.  Implement  skill  hardening  in  AGENTS.md  4.  Compact  pin  hardening  in  host  AGENTS.md";

        let block = format!("{L1}\n{L2}\n{L3LINE}\n{L4}");
        let mut once = StreamRepetitionGuard::default();
        once.append(SamplingChannel::Reasoning, &block);
        assert!(
            !once.is_looping(SamplingChannel::Reasoning),
            "one joined block must not stop"
        );

        let mut twice = StreamRepetitionGuard::default();
        twice.append(SamplingChannel::Reasoning, &block);
        twice.append(SamplingChannel::Reasoning, "\n");
        twice.append(SamplingChannel::Reasoning, &block);
        assert!(
            !twice.is_looping(SamplingChannel::Reasoning),
            "two copies must not stop"
        );

        let mut guard = StreamRepetitionGuard::default();
        let mut stream = String::new();
        for (cycle_i, second) in [CYCLE0, CYCLE1, CYCLE2].into_iter().enumerate() {
            let lines = [L1, second, L3LINE, L4];
            for (line_i, line) in lines.into_iter().enumerate() {
                guard.append(SamplingChannel::Reasoning, line);
                stream.push_str(line);
                // Cycle 2's junctions must not rebuild the 64-character
                // pair of the implement line and the compact line.
                let sep = if cycle_i == 2 && (line_i == 1 || line_i == 2) {
                    " \n"
                } else {
                    "\n"
                };
                guard.append(SamplingChannel::Reasoning, sep);
                stream.push_str(sep);
            }
        }

        let width = 64usize;
        let mut starts: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        let n = stream.len();
        let mut i = 0usize;
        while i + width <= n {
            if stream.is_char_boundary(i) && stream.is_char_boundary(i + width) {
                let window = &stream[i..i + width];
                if window.contains(char::is_whitespace) {
                    starts.entry(window).or_default().push(i);
                }
            }
            i += 1;
        }
        let triple = starts.values().any(|at| {
            let mut count = 0usize;
            let mut last: Option<usize> = None;
            for &pos in at {
                let far = match last {
                    Some(prev) => pos >= prev + width,
                    None => true,
                };
                if far {
                    count += 1;
                    last = Some(pos);
                    if count >= 3 {
                        return true;
                    }
                }
            }
            false
        });
        assert!(
            !triple,
            "fewer than three identical 64-character windows at least 64 apart"
        );
        assert!(
            guard.is_looping(SamplingChannel::Reasoning),
            "four-line hardening list plus smear must stop the turn, got continue"
        );
        match guard.error(SamplingChannel::Reasoning, 1) {
            SamplingError::RepetitiveGeneration {
                channel,
                aborted_at_chunk,
            } => {
                assert_eq!(channel, SamplingChannel::Reasoning.as_str());
                assert_eq!(aborted_at_chunk, Some(1));
                assert!(
                    REPETITIVE_GENERATION_USER_MESSAGE.contains("repeating the same sentence"),
                    "user-facing stop must name repeating sentence, got {REPETITIVE_GENERATION_USER_MESSAGE}"
                );
            }
            other => panic!("expected RepetitiveGeneration, got {other:?}"),
        }
    }

    /// Markdown job table: header, dash row, and data rows. Each data row
    /// has a different name, then 24.0 minutes, 1.64m, just started, and
    /// still open. Space padding is real and well under 256 characters.
    /// Different padded rows are different sentences and must not stop.
    #[test]
    fn padded_job_table_with_different_names_does_not_stop_the_turn() {
        let table = "\
| job         | wall             | tokens   | state          | status       |
| ----------- | ---------------- | -------- | -------------- | ------------ |
| Adastria    | 24.0 minutes     | 1.64m    | just started   | still open   |
| Bellerophon | 24.0 minutes     | 1.64m    | just started   | still open   |
| Callisto    | 24.0 minutes     | 1.64m    | just started   | still open   |
";
        for name in ["Adastria", "Bellerophon", "Callisto"] {
            assert!(table.contains(name), "data row must name {name}");
        }
        assert!(
            table.contains("24.0 minutes")
                && table.contains("1.64m")
                && table.contains("just started")
                && table.contains("still open"),
            "data rows must carry the shared job cells"
        );
        assert!(
            table.lines().any(|line| line.contains("---")),
            "table must include a dash row"
        );
        let mut best = 0usize;
        let mut run = 0usize;
        let mut prev: Option<char> = None;
        for ch in table.chars() {
            if prev == Some(ch) {
                run += 1;
            } else {
                prev = Some(ch);
                run = 1;
            }
            if run > best {
                best = run;
            }
        }
        assert!(
            best < 64,
            "space padding must stay well under 256, longest identical run was {best}"
        );
        let tail = tail_window(table);
        assert!(
            !is_repetitive(table),
            "padded job table must not stop the turn; smear={} sentence_units={} line_units={} longest_run={best}",
            repeated_block_survives_smear(tail),
            trailing_units_loop(split_sentences(tail)),
            trailing_units_loop(split_nonempty_lines(tail)),
        );
    }

    /// This exact sentence three times must stop the turn.
    #[test]
    fn bellerophon_waiting_sentence_three_times_stops_the_turn() {
        const SENTENCE: &str = "I am Bellerophon. I am waiting for the L3s to complete their work.";
        assert!(!is_repetitive(SENTENCE), "one copy must not stop");
        let twice = format!("{SENTENCE}\n{SENTENCE}");
        assert!(!is_repetitive(&twice), "two copies must not stop");
        let thrice = format!("{SENTENCE}\n{SENTENCE}\n{SENTENCE}");
        assert!(
            is_repetitive(&thrice),
            "three copies of the Bellerophon waiting sentence must stop the turn"
        );
    }

    /// 255 spaces must not stop. The 256th identical character must stop.
    /// 200 spaces, one other character, then 200 spaces must not stop.
    #[test]
    fn character_run_stops_at_the_256th_identical_character() {
        assert!(
            !is_repetitive(&" ".repeat(255)),
            "255 spaces in a row must not stop"
        );
        assert!(
            is_repetitive(&" ".repeat(256)),
            "the 256th identical character must stop"
        );
        let mut broken = " ".repeat(200);
        broken.push('x');
        broken.push_str(&" ".repeat(200));
        assert!(
            !is_repetitive(&broken),
            "200 spaces, one other character, then 200 spaces must not stop"
        );
    }

    /// Operator screenshot Wed Oct 7, 2026, 4:17 PM. Six status rows repeat
    /// the cell `no sample was printed` (21 characters, under the 24-character
    /// phrase minimum). Three rows share a 69-character tail, which is long
    /// enough for the 64-character smear block three times. That table must
    /// not stop. The same prose sentence at the short-phrase threshold still
    /// must stop.
    #[test]
    fn status_table_repeating_no_sample_was_printed_is_not_a_repeating_sentence() {
        let cell = "no sample was printed";
        assert!(
            cell.len() < MIN_PHRASE_CHARS,
            "the repeated cell must stay under the {MIN_PHRASE_CHARS}-character phrase minimum, got {}",
            cell.len()
        );
        let shared = " minutes | 80.0k | not started | no sample was printed | still open |";
        assert!(
            shared.len() >= SMEAR_BLOCK_CHARS,
            "shared row tail must reach the {SMEAR_BLOCK_CHARS}-character smear block, got {}",
            shared.len()
        );
        let table = "\
| Job | Estimate wall | Estimate nested tokens | Actual wall | Actual nested tokens | Under / over |
| --- | --- | --- | --- | --- | --- |
| How a credits click can switch to limits | 15 minutes | 80.0k | 4 minutes 3 seconds | no sample was printed | under on wall; tokens were not printed |
| View-plan outline test | 15 minutes | 80.0k | not started | no sample was printed | still open |
| Header click test | 20 minutes | 100.0k | not started | no sample was printed | still open |
| Contract sentences | 10 minutes | 40.0k | not started | no sample was printed | still open |
| Red compile | 32 minutes | 80.0k | not started | no sample was printed | still open |
| White frame paint | 15 minutes | 80.0k | not started | no sample was printed | still open |
";
        assert_eq!(
            table.matches(cell).count(),
            6,
            "the screenshot has six status rows repeating `{cell}`"
        );
        assert!(
            table.matches(shared).count() >= MIN_LONG_REPEATS,
            "three rows must share a smear-length tail, got {}",
            table.matches(shared).count()
        );
        assert!(
            !is_repetitive(table),
            "a status table that repeats `{cell}` must not stop the turn"
        );
        let sentence = "I am repeating this exact prose sentence. ";
        assert!(
            sentence.len() >= MIN_PHRASE_CHARS && sentence.len() < LONG_PHRASE_CHARS,
            "the prose sentence must use the short-phrase threshold"
        );
        assert!(
            !is_repetitive(&sentence.repeat(5)),
            "five copies of one prose sentence must not stop"
        );
        assert!(
            is_repetitive(&sentence.repeat(MIN_SHORT_REPEATS)),
            "{} copies of one prose sentence must still stop",
            MIN_SHORT_REPEATS
        );
    }

    /// GitHub #223. Four copies of a short phrase is ordinary restatement
    /// and must not stop the turn. A true runaway still must:
    /// [`MIN_SHORT_REPEATS`] copies of that same short phrase, and three
    /// copies of the dest-encoder-skip pair from GitHub #133. Do not
    /// delete this breaker. Five copies is not the trip; see
    /// `nested_reviewer_short_verdict_repeated_a_few_times_does_not_stop_the_turn`.
    #[test]
    fn short_repeated_phrase_does_not_stop_the_turn_runaway_loop_still_does() {
        let short = "Let me try that once more. ";
        assert!(
            short.len() >= MIN_PHRASE_CHARS && short.len() < LONG_PHRASE_CHARS,
            "fixture must use the short-phrase threshold, got {}",
            short.len()
        );

        let mut four = StreamRepetitionGuard::default();
        four.append(SamplingChannel::Text, &short.repeat(4));
        assert!(
            !four.is_looping(SamplingChannel::Text),
            "four copies of a short phrase must not stop the turn"
        );
        assert!(
            !is_repetitive(&short.repeat(4)),
            "four copies of a short phrase must not count as a loop"
        );

        let mut runaway = StreamRepetitionGuard::default();
        runaway.append(SamplingChannel::Text, &short.repeat(MIN_SHORT_REPEATS));
        assert!(
            runaway.is_looping(SamplingChannel::Text),
            "{MIN_SHORT_REPEATS} copies of a short phrase must still stop"
        );
        assert!(
            is_repetitive(&short.repeat(MIN_SHORT_REPEATS)),
            "{MIN_SHORT_REPEATS} copies of a short phrase must still count as a loop"
        );
        match runaway.error(SamplingChannel::Text, 1) {
            SamplingError::RepetitiveGeneration {
                channel,
                aborted_at_chunk,
            } => {
                assert_eq!(channel, SamplingChannel::Text.as_str());
                assert_eq!(aborted_at_chunk, Some(1));
                assert!(
                    REPETITIVE_GENERATION_USER_MESSAGE.contains("repeating the same sentence"),
                    "user-facing stop must name repeating sentence, got {REPETITIVE_GENERATION_USER_MESSAGE}"
                );
            }
            other => panic!("expected RepetitiveGeneration, got {other:?}"),
        }

        let one = format!("{DEST_ENCODER_SKIP_LOOP} ");
        assert!(
            !is_repetitive(&one.repeat(2)),
            "two copies of the dest-encoder-skip pair must still not stop"
        );
        assert!(
            is_repetitive(&one.repeat(3)),
            "three copies of `{DEST_ENCODER_SKIP_LOOP}` must still stop"
        );
    }

    /// GitHub #223 follow-up. Operator 2026-10-21: "The first reviewer
    /// stopped on a repeating sentence. This is concerning to see in one
    /// of your L2s." Prior land raised MIN_SHORT_REPEATS from 4 to 5.
    /// That is not done. A nested L3 reviewer finishing a report that
    /// restates a short PASS/FAIL verdict a few times must not hit
    /// Stopped: repeating sentence. A real tight loop still must.
    #[test]
    fn nested_reviewer_short_verdict_repeated_a_few_times_does_not_stop_the_turn() {
        let operator = "The first reviewer stopped on a repeating sentence. This is concerning to see in one of your L2s.";
        assert_eq!(
            operator,
            "The first reviewer stopped on a repeating sentence. This is concerning to see in one of your L2s.",
            "quote the Operator outcome; this death is a product miss, not a normal review path"
        );

        let pass = "L3 reviewer PASS the contract. ";
        let fail = "L3 reviewer FAIL the contract. ";
        for verdict in [pass, fail] {
            assert!(
                verdict.len() >= MIN_PHRASE_CHARS && verdict.len() < LONG_PHRASE_CHARS,
                "fixture must use the short-phrase threshold, got {} for {verdict}",
                verdict.len()
            );
            // A few times: five copies is the prior land's trip; seven is
            // still a finishing restatement, not a tight loop.
            for copies in [5usize, 7] {
                let mut guard = StreamRepetitionGuard::default();
                guard.append(SamplingChannel::Text, &verdict.repeat(copies));
                assert!(
                    !guard.is_looping(SamplingChannel::Text),
                    "{copies} copies of a nested reviewer short verdict must not stop the turn"
                );
                assert!(
                    !is_repetitive(&verdict.repeat(copies)),
                    "{copies} copies of a nested reviewer short verdict must not count as a loop"
                );
            }
        }

        let mut loop_guard = StreamRepetitionGuard::default();
        loop_guard.append(SamplingChannel::Text, &pass.repeat(MIN_SHORT_REPEATS));
        assert!(
            loop_guard.is_looping(SamplingChannel::Text),
            "{MIN_SHORT_REPEATS} copies of that short verdict is a tight loop and must still stop"
        );
        assert!(
            is_repetitive(&pass.repeat(MIN_SHORT_REPEATS)),
            "{MIN_SHORT_REPEATS} copies of that short verdict must still count as a loop"
        );
        match loop_guard.error(SamplingChannel::Text, 1) {
            SamplingError::RepetitiveGeneration {
                channel,
                aborted_at_chunk,
            } => {
                assert_eq!(channel, SamplingChannel::Text.as_str());
                assert_eq!(aborted_at_chunk, Some(1));
                assert!(
                    REPETITIVE_GENERATION_USER_MESSAGE.contains("repeating the same sentence"),
                    "user-facing stop must name repeating sentence, got {REPETITIVE_GENERATION_USER_MESSAGE}"
                );
            }
            other => panic!("expected RepetitiveGeneration, got {other:?}"),
        }

        let one = format!("{DEST_ENCODER_SKIP_LOOP} ");
        assert!(
            !is_repetitive(&one.repeat(2)),
            "two copies of the dest-encoder-skip pair must still not stop"
        );
        assert!(
            is_repetitive(&one.repeat(3)),
            "three copies of `{DEST_ENCODER_SKIP_LOOP}` must still stop"
        );
    }

    /// Three distinct mail-vps / qemu-ga paragraphs share a 66-character
    /// opening. The 64-byte smear window matches three times even though
    /// the tails diverge (false positive). The stop JSONL must record the
    /// rule, that 64-byte match, repeat_count, byte offsets, a timestamp,
    /// and the scored tail. Isolate HOME so this test does not write the
    /// operator's real `$HOME/.agents/logs/repetition-stops.log`.
    #[test]
    fn repetition_stop_log_records_rule_match_and_tail_for_smear_false_positive() {
        const OPENING: &str = "The mail-vps qemu-ga guest-shutdown is not an in-guest OOM killed.";
        const P1: &str = "The mail-vps qemu-ga guest-shutdown is not an in-guest OOM killed. Journal boot minus two shows guest-shutdown at 20:20:37.";
        const P2: &str = "The mail-vps qemu-ga guest-shutdown is not an in-guest OOM killed. Journal boot minus one shows guest-shutdown at 20:34:31.";
        const P3: &str = "The mail-vps qemu-ga guest-shutdown is not an in-guest OOM killed. Current boot journal through 21:10 has only guest-ping.";
        assert_eq!(
            OPENING,
            "The mail-vps qemu-ga guest-shutdown is not an in-guest OOM killed."
        );
        assert_eq!(
            OPENING.len(),
            66,
            "shared opening must be 66 bytes, got {}",
            OPENING.len()
        );
        assert_eq!(OPENING.chars().count(), 66);
        assert!(
            OPENING.contains("mail-vps") && OPENING.contains("qemu-ga"),
            "fixture must be the mail-vps / qemu-ga shared opening, got {OPENING}"
        );
        assert!(
            OPENING.len() > SMEAR_BLOCK_CHARS,
            "66-char opening must cover the {SMEAR_BLOCK_CHARS}-byte smear window"
        );
        for para in [P1, P2, P3] {
            assert!(
                para.starts_with(OPENING),
                "each paragraph must share the 66-char opening, got {para}"
            );
        }
        assert_ne!(P1, P2);
        assert_ne!(P2, P3);
        assert_ne!(P1, P3);
        assert!(
            !P1.starts_with(P2)
                && !P2.starts_with(P1)
                && !P1.starts_with(P3)
                && !P3.starts_with(P1)
                && !P2.starts_with(P3)
                && !P3.starts_with(P2),
            "paragraph tails must diverge; a shared opening is not one repeated sentence"
        );

        let body = format!("{P1}\n\n{P2}\n\n{P3}");
        let scored_tail = tail_window(&body);

        static HOME_LOCK: Mutex<()> = Mutex::new(());
        let _home_lock = HOME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let isolated = tempfile::TempDir::new().expect("isolated HOME for repetition-stops.log");
        let _home = EnvGuard::set("HOME", isolated.path());
        let log_path = isolated
            .path()
            .join(".agents")
            .join("logs")
            .join("repetition-stops.log");

        let mut guard = StreamRepetitionGuard::default();
        guard.append(SamplingChannel::Text, P1);
        guard.append(SamplingChannel::Text, "\n\n");
        guard.append(SamplingChannel::Text, P2);
        guard.append(SamplingChannel::Text, "\n\n");
        guard.append(SamplingChannel::Text, P3);
        match guard.error(SamplingChannel::Text, 1) {
            SamplingError::RepetitiveGeneration { .. } => {}
            other => panic!("expected RepetitiveGeneration, got {other:?}"),
        }

        let log = std::fs::read_to_string(&log_path).unwrap_or_else(|e| {
            panic!(
                "repetition-stops.log must exist at $HOME/.agents/logs/repetition-stops.log ({}), got {e}",
                log_path.display()
            )
        });
        let line = log
            .lines()
            .rev()
            .find(|row| !row.trim().is_empty())
            .unwrap_or_else(|| {
                panic!("repetition-stops.log must contain a JSONL stop entry, got {log:?}")
            });
        let entry: serde_json::Value = serde_json::from_str(line).unwrap_or_else(|e| {
            panic!("repetition-stops.log line must be JSON, got {line:?}: {e}")
        });

        assert_eq!(
            entry.get("rule").and_then(|v| v.as_str()),
            Some("smear_block"),
            "JSONL must record rule smear_block, got {entry}"
        );
        let logged_matched = entry
            .get("matched")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| {
                panic!("JSONL must record the 64-byte matched substring, got {entry}")
            });
        assert_eq!(
            logged_matched.len(),
            SMEAR_BLOCK_CHARS,
            "matched substring must be {SMEAR_BLOCK_CHARS} bytes, got {} ({logged_matched:?})",
            logged_matched.len()
        );
        assert!(
            OPENING.contains(logged_matched),
            "matched 64-byte substring must be the shared mail-vps / qemu-ga opening window, got {logged_matched:?}"
        );
        let repeat_count = entry
            .get("repeat_count")
            .and_then(|v| v.as_u64())
            .unwrap_or_else(|| panic!("JSONL must record repeat_count, got {entry}"));
        assert!(
            repeat_count >= 3,
            "repeat_count must be at least 3, got {repeat_count}"
        );
        let offsets = entry
            .get("byte_offsets")
            .and_then(|v| v.as_array())
            .unwrap_or_else(|| panic!("JSONL must record byte_offsets as an array, got {entry}"));
        assert!(
            offsets.len() >= 3,
            "byte_offsets must record at least three smear hits, got {offsets:?}"
        );
        let mut last = None;
        for off in offsets {
            let n = off
                .as_u64()
                .unwrap_or_else(|| panic!("byte offset must be a number, got {off}"))
                as usize;
            let slice = body
                .get(n..n + SMEAR_BLOCK_CHARS)
                .or_else(|| scored_tail.get(n..n + SMEAR_BLOCK_CHARS));
            assert_eq!(
                slice,
                Some(logged_matched),
                "byte offset {n} must point at the 64-byte matched substring"
            );
            if let Some(prev) = last {
                assert!(
                    n >= prev + SMEAR_BLOCK_CHARS,
                    "smear hits must be at least {SMEAR_BLOCK_CHARS} bytes apart, got {prev} then {n}"
                );
            }
            last = Some(n);
        }
        let timestamp = entry
            .get("timestamp")
            .unwrap_or_else(|| panic!("JSONL must record timestamp, got {entry}"));
        assert!(
            timestamp.as_str().is_some_and(|s| !s.is_empty())
                || timestamp.as_i64().is_some_and(|n| n > 0)
                || timestamp.as_u64().is_some_and(|n| n > 0),
            "timestamp must be a non-empty string or a positive unix time, got {timestamp}"
        );
        let logged_tail = entry
            .get("tail_window")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| panic!("JSONL must record tail_window as a string, got {entry}"));
        assert_eq!(
            logged_tail, scored_tail,
            "tail_window must be the scored tail"
        );
    }
}

#[cfg(test)]
#[path = "distinct_advisory_urls.rs"]
mod distinct_advisory_urls;

#[cfg(test)]
#[path = "reasoning_paragraph_loop.rs"]
mod reasoning_paragraph_loop;
