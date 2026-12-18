//! Paraphrased-paragraph loop on the reasoning channel.
//! Wired from `stream/mod.rs` as `reasoning_paragraph_loop`.
//!
//! Exact-repeat and smear stay on [`WINDOW_CHARS`]. Reasoning paragraphs use a
//! separate 4096-byte window, split on blank lines. Four consecutive
//! near-duplicates trip. The hook belongs in
//! [`StreamRepetitionGuard::is_looping`] for [`SamplingChannel::Reasoning`]
//! only, not inside [`is_repetitive`].
//!
//! Adjacent PARA_1..PARA_6 paraphrase pairs score only 0.07-0.33 on lowercased
//! word 3-gram Jaccard, so a 0.6 3-gram threshold would fail the trip tests.
//! Ordinary reasoning prose that was wrongly stopped scores 0.05-0.11 on the
//! same 3-gram measure, which overlaps the fixtures, so no 3-gram threshold
//! separates them. Lowercased single-word Jaccard puts adjacent fixture pairs
//! at 0.41-0.71. Measure and threshold live next to
//! `REASONING_PARAGRAPH_JACCARD`.
//! Paragraphs shorter than 20 alphanumeric words are not compared and neither
//! count nor reset the four-in-a-row run.

use std::sync::Mutex;

use super::*;
use crate::events::SamplingChannel;
use xai_grok_sampling_types::SamplingError;
use xai_grok_test_support::EnvGuard;

/// Reasoning paragraph window. Do not trim this to [`WINDOW_CHARS`].
const REASONING_PARAGRAPH_WINDOW_BYTES: usize = 4096;
/// Same 64-byte smear window as `dest_encoder_skip_repetition_tests`.
const SMEAR_BLOCK_CHARS: usize = 64;

const PARA_1: &str = "The persist crate tests still need a helper that records the last tool call count before the nested child is killed after ten minutes of stalled reasoning with no advance in tool calls or turns on the child view while the coordinating session waits for a cancelled finish from that nested specialist. That nested turn still shows no tool call and no turn count advance on the child.";
const PARA_2: &str = "The persist crate helper still needs tests which log that latest tool invoke tally before this nested child gets cancelled after ten minutes of frozen thinking with no movement in tool calls or turns on this child view while that coordinating session waits for a cancelled close from this nested specialist. This nested turn still shows no tool invoke and no turn tally movement on the child.";
const PARA_3: &str = "The persist crate tests continue requiring a fixture storing the prior tool call number before the nested child is stopped after ten minutes of stuck reasoning without progress in tool calls or turns on the child pane while the coordinating parent waits for a cancelled finish from this nested implementer. The nested turn continues showing no tool call and no turn number progress on the pane.";
const PARA_4: &str = "The persist crate helper continues needing checks logging the previous tool invoke total before this nested child becomes cancelled after ten minutes of frozen thought without movement in tool calls or turns on this child pane while this coordinating parent awaits a cancelled close from that nested implementer. The nested turn continues showing no tool invoke and no turn total movement on the pane.";
const PARA_5: &str = "The persist crate tests keep needing a helper recording last tool call count before the nested agent is killed after ten minutes of stalled reasoning with no advance in shell calls or turns on the nested view while the coordinating L2 waits for a cancelled finish from that nested reviewer. The nested turn keeps showing no shell call and no turn count advance on the nested view.";
const PARA_6: &str = "The persist crate helper keeps needing tests logging last tool invoke count before the nested agent is stopped after ten minutes of stalled thinking with no advance in shell calls or turns on the nested view while this coordinating L2 awaits a cancelled close from this nested reviewer. The nested turn keeps showing no shell invoke and no turn count advance on the nested view.";

const PARAS: [&str; 6] = [PARA_1, PARA_2, PARA_3, PARA_4, PARA_5, PARA_6];

fn join_paragraphs(paras: &[&str]) -> String {
    paras.join("\n\n")
}

fn feed_reasoning(guard: &mut StreamRepetitionGuard, paras: &[&str]) {
    for (i, para) in paras.iter().enumerate() {
        if i > 0 {
            guard.append(SamplingChannel::Reasoning, "\n\n");
        }
        guard.append(SamplingChannel::Reasoning, para);
    }
}

fn alphanumeric_word_count(para: &str) -> usize {
    super::normalize_words(para).len()
}

fn trigram_jaccard(a: &str, b: &str) -> f64 {
    super::jaccard_shingles(&super::word_trigrams(a), &super::word_trigrams(b))
}

/// Distinct reasoning paragraphs that share an opener. Tails must stay
/// different so four-in-a-row cannot treat them as paraphrases.
const DISTINCT_OPENER: &str = "The persist crate tests ";
const DISTINCT_OPENER_PARAS: [&str; 4] = [
    "The persist crate tests still sit at occupancy forty nine and HostKernel stays closed so the builder slot is the only remote Lean.",
    "The persist crate tests name the Unix lock on the login auth file as file lock and do not add fields to the nested attempt info.",
    "The persist crate tests keep included SuperGrok period limits distinct from SuperGrok dollar credits and from console team prepaid meters.",
    "The persist crate tests leave just check-remote as the one live builder gate and never start cargo or rustc on this laptop.",
];

/// Ordinary reasoning prose. Adjacent lowercased word 3-gram Jaccard is in
/// 0.05-0.11, which overlaps the paraphrase fixtures (0.07-0.33), so a 3-gram
/// threshold cannot separate these from PARA_1..PARA_6.
const UNRELATED_REASONING_1: &str = "Occupancy stays at forty nine names on the Systems Lean probe and HostKernel stays closed at seven hundred seventy nine lines so the builder slot is the only remote Lean job on the nested child. The mill compile runs niced on surmount-1 with one Lean thread while this laptop never starts lake for the current session before the next step. A second occupancy prove does not prove fifty names and does not reopen the kernel file on the nested tree.";
const UNRELATED_REASONING_2: &str = "Included SuperGrok period limits are the subscription quota for the current session and they are not SuperGrok dollar credits and not console team prepaid on the nested child. A grok-oss limits printout is a client view rather than xAI billing truth for the current workspace before the next step. Matching nextReset across personal and business workspaces does not prove those identities share one pool on the nested account.";
const UNRELATED_REASONING_3: &str = "Operator facing language for the Unix lock on the login auth file is file lock and comments may keep the libc wrapper name when they name the syscall on the nested child. Agents never create a git commit and never disable GPG signing for the current session before the next step. A real TTY runs the signed commit after the tree is ready and that does not prove the lock name changed on the nested comments.";
const UNRELATED_REASONING_4: &str = "Plan present is not Approve and empty freeform Enter never Approves the session plan on the nested child. The idle CTAs are Approve, Comment, Revise, and Exit after the panel is shown for the current session before the next step. Nested explore and implement start only after a real Approve click and a success toast that said approved does not prove those implement jobs started on the nested dashboard.";
const UNRELATED_REASONING_PARAS: [&str; 4] = [
    UNRELATED_REASONING_1,
    UNRELATED_REASONING_2,
    UNRELATED_REASONING_3,
    UNRELATED_REASONING_4,
];

/// True when a 64-byte window appears three times at least 64 bytes apart.
/// Fixture guard so exact-repeat / smear cannot be the trip.
fn has_triple_smear_block(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < SMEAR_BLOCK_CHARS * 3 {
        return false;
    }
    let Some(last) = bytes.len().checked_sub(SMEAR_BLOCK_CHARS) else {
        return false;
    };
    for i in 0..=last {
        let Some(needle) = bytes.get(i..i + SMEAR_BLOCK_CHARS) else {
            continue;
        };
        let mut hits = 1usize;
        let mut j = i + SMEAR_BLOCK_CHARS;
        while j <= last {
            let Some(window) = bytes.get(j..j + SMEAR_BLOCK_CHARS) else {
                break;
            };
            if window == needle {
                hits += 1;
                if hits >= 3 {
                    return true;
                }
                j += SMEAR_BLOCK_CHARS;
            } else {
                j += 1;
            }
        }
    }
    false
}

/// Six consecutive paraphrased reasoning paragraphs must stop the turn.
/// The persist crate tests / persist crate helper restatements are the fixture.
#[test]
fn reasoning_paraphrased_paragraph_loop_stops_the_turn() {
    assert_eq!(WINDOW_CHARS, 768, "exact-repeat and smear window stays 768");
    assert_eq!(
        REASONING_PARAGRAPH_WINDOW_BYTES, 4096,
        "reasoning paragraphs use a 4 KB window"
    );
    for para in PARAS {
        assert!(
            !para.contains("\n\n"),
            "each fixture paragraph is one blank-line unit"
        );
        assert!(
            para.starts_with("The persist crate tests ")
                || para.starts_with("The persist crate helper "),
            "fixture stays in the persist crate tests / helper spirit, got {para}"
        );
    }

    let joined = join_paragraphs(&PARAS);
    assert!(
        joined.len() > WINDOW_CHARS,
        "six paragraphs must exceed the 768-char exact-repeat window so a 4 KB reasoning window is required, got {}",
        joined.len()
    );
    assert!(
        joined.len() <= REASONING_PARAGRAPH_WINDOW_BYTES,
        "six paragraphs must fit in the 4 KB reasoning window, got {}",
        joined.len()
    );
    assert!(
        !has_triple_smear_block(&joined),
        "fixture must not trip the 64-byte smear rule"
    );
    assert!(
        !is_repetitive(&joined),
        "paraphrased paragraphs must not trip exact-repeat or smear; is_looping on reasoning is the new rule"
    );

    let first_three_paras = [PARA_1, PARA_2, PARA_3];
    let first_three = join_paragraphs(&first_three_paras);
    let mut three = StreamRepetitionGuard::default();
    feed_reasoning(&mut three, &first_three_paras);
    assert!(
        !is_repetitive(&first_three),
        "three paraphrases must not trip exact-repeat or smear"
    );
    assert!(
        !three.is_looping(SamplingChannel::Reasoning),
        "three consecutive paraphrases are not four; must not stop"
    );

    let mut reasoning = StreamRepetitionGuard::default();
    feed_reasoning(&mut reasoning, &PARAS);
    assert!(
        reasoning.is_looping(SamplingChannel::Reasoning),
        "six consecutive paraphrased reasoning paragraphs must stop the turn"
    );
    match reasoning.error(SamplingChannel::Reasoning, 1) {
        SamplingError::RepetitiveGeneration { channel, .. } => {
            assert_eq!(channel, "reasoning");
        }
        other => panic!("expected RepetitiveGeneration, got {other:?}"),
    }

    let mut output = StreamRepetitionGuard::default();
    for (i, para) in PARAS.iter().enumerate() {
        if i > 0 {
            output.append(SamplingChannel::Text, "\n\n");
        }
        output.append(SamplingChannel::Text, para);
    }
    assert!(
        !output.is_looping(SamplingChannel::Text),
        "the paraphrased-paragraph rule is reasoning only; output must not stop"
    );
}

/// Distinct reasoning paragraphs that share an opener must not stop.
/// Four paragraphs so this actually exercises the 4-in-a-row rule.
#[test]
fn distinct_reasoning_paragraphs_with_shared_opener_do_not_stop() {
    assert!(
        DISTINCT_OPENER.len() < SMEAR_BLOCK_CHARS,
        "shared opener must stay under the 64-byte smear window, got {}",
        DISTINCT_OPENER.len()
    );

    let paras = DISTINCT_OPENER_PARAS;
    for para in paras {
        assert!(
            para.starts_with(DISTINCT_OPENER),
            "each distinct paragraph must share the opener {DISTINCT_OPENER:?}, got {para}"
        );
        assert!(!para.contains("\n\n"), "each paragraph is one unit");
        assert!(
            alphanumeric_word_count(para) >= 20,
            "opener fixture must be long enough to be compared, got {} words: {para:?}",
            alphanumeric_word_count(para)
        );
    }
    let mut tails = paras
        .iter()
        .map(|p| p.strip_prefix(DISTINCT_OPENER).unwrap_or(p));
    let tail_a = tails
        .next()
        .expect("distinct fixture has a first paragraph");
    let tail_b = tails
        .next()
        .expect("distinct fixture has a second paragraph");
    let tail_c = tails
        .next()
        .expect("distinct fixture has a third paragraph");
    let tail_d = tails
        .next()
        .expect("distinct fixture has a fourth paragraph");
    assert_ne!(tail_a, tail_b);
    assert_ne!(tail_a, tail_c);
    assert_ne!(tail_a, tail_d);
    assert_ne!(tail_b, tail_c);
    assert_ne!(tail_b, tail_d);
    assert_ne!(tail_c, tail_d);

    let joined = join_paragraphs(&paras);
    assert!(
        !has_triple_smear_block(&joined),
        "distinct tails must not share a 64-byte smear window three times"
    );
    assert!(
        !is_repetitive(&joined),
        "distinct paragraphs with a shared opener must not trip exact-repeat or smear"
    );

    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        !guard.is_looping(SamplingChannel::Reasoning),
        "four distinct reasoning paragraphs that share an opener must not stop"
    );
    assert!(
        !guard.is_looping(SamplingChannel::Text),
        "output channel stays quiet"
    );
}

#[test]
fn reasoning_paragraph_loop_does_not_trip_on_three_paraphrases() {
    let paras = [PARA_1, PARA_2, PARA_3];
    let joined = join_paragraphs(&paras);
    assert!(
        !is_repetitive(&joined),
        "three paraphrases must not trip exact-repeat or smear"
    );
    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        !guard.is_looping(SamplingChannel::Reasoning),
        "three paraphrases must not trip the four-in-a-row paragraph loop"
    );
}

#[test]
fn reasoning_paragraph_loop_trips_on_four_paraphrases() {
    let paras = [PARA_1, PARA_2, PARA_3, PARA_4];
    let joined = join_paragraphs(&paras);
    assert!(
        joined.len() > WINDOW_CHARS,
        "joined body must exceed the smear window"
    );
    assert!(
        !has_triple_smear_block(&joined),
        "four paraphrases must not trip the 64-byte smear rule"
    );
    assert!(
        !is_repetitive(&joined),
        "four paraphrases must not trip exact-repeat or smear"
    );
    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        guard.is_looping(SamplingChannel::Reasoning),
        "four paraphrases must trip the four-in-a-row paragraph loop"
    );
    assert!(
        !guard.is_looping(SamplingChannel::Text),
        "paragraph near-duplicate must not run on the output channel"
    );
}

#[test]
fn reasoning_paragraph_loop_does_not_trip_on_four_distinct_paragraphs_with_shared_opener() {
    let paras = DISTINCT_OPENER_PARAS;
    for para in paras {
        assert!(
            para.starts_with(DISTINCT_OPENER),
            "fixture must share the opener {DISTINCT_OPENER:?}: {para:?}"
        );
        assert!(
            alphanumeric_word_count(para) >= 20,
            "opener fixture must be long enough to be compared, got {} words",
            alphanumeric_word_count(para)
        );
    }
    let joined = join_paragraphs(&paras);
    assert!(
        !is_repetitive(&joined),
        "distinct tails must not trip exact-repeat or smear"
    );
    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        !guard.is_looping(SamplingChannel::Reasoning),
        "four distinct paragraphs that share an opener must not trip four-in-a-row"
    );
}

#[test]
fn reasoning_paragraph_loop_does_not_trip_on_four_unrelated_reasoning_paragraphs() {
    let paras = UNRELATED_REASONING_PARAS;
    for para in paras {
        let words = alphanumeric_word_count(para);
        assert!(
            words >= 40,
            "unrelated reasoning fixture must be at least 40 words, got {words}: {para:?}"
        );
    }
    for pair in paras.windows(2) {
        let j = trigram_jaccard(pair[0], pair[1]);
        assert!(
            (0.05..=0.11).contains(&j),
            "adjacent 3-gram Jaccard of ordinary reasoning must stay in 0.05-0.11 \
             (overlaps paraphrase fixtures 0.07-0.33, so a 3-gram threshold cannot \
             separate them), got {j}"
        );
    }
    let joined = join_paragraphs(&paras);
    assert!(
        joined.len() > WINDOW_CHARS,
        "joined body must exceed the smear window"
    );
    assert!(
        !is_repetitive(&joined),
        "unrelated reasoning must not trip exact-repeat or smear"
    );
    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        !guard.is_looping(SamplingChannel::Reasoning),
        "four unrelated reasoning paragraphs must not trip four-in-a-row"
    );
}

#[test]
fn reasoning_paragraph_loop_ignores_short_paragraphs_between_paraphrases() {
    const SHORT: &str = "This line is only filler.";
    assert_eq!(
        alphanumeric_word_count(SHORT),
        5,
        "short fixture must be under 20 words so it is not compared"
    );
    for para in [PARA_1, PARA_2, PARA_3, PARA_4] {
        assert!(
            alphanumeric_word_count(para) >= 20,
            "paraphrase fixture must be long enough to be compared"
        );
    }
    let paras = [PARA_1, PARA_2, SHORT, PARA_3, PARA_4];
    let joined = join_paragraphs(&paras);
    assert!(
        !is_repetitive(&joined),
        "short filler plus paraphrases must not trip exact-repeat or smear"
    );
    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        guard.is_looping(SamplingChannel::Reasoning),
        "paragraphs shorter than 20 words must not count or reset the four-in-a-row run"
    );
}

#[test]
fn repetition_error_log_names_reasoning_paragraph_near_duplicate_rule() {
    let paras = [PARA_1, PARA_2, PARA_3, PARA_4];
    let mut guard = StreamRepetitionGuard::default();
    feed_reasoning(&mut guard, &paras);
    assert!(
        guard.is_looping(SamplingChannel::Reasoning),
        "four paraphrases must trip before error() is asked to log the stop"
    );

    static HOME_LOCK: Mutex<()> = Mutex::new(());
    let _home_lock = HOME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let isolated = tempfile::TempDir::new().expect("isolated HOME for repetition-stops.log");
    let _home = EnvGuard::set("HOME", isolated.path());
    let log_path = isolated
        .path()
        .join(".agents")
        .join("logs")
        .join("repetition-stops.log");

    match guard.error(SamplingChannel::Reasoning, 1) {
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
    assert!(
        line.contains("reasoning_paragraph_near_duplicate"),
        "log line from StreamRepetitionGuard::error() must name rule reasoning_paragraph_near_duplicate, got {line}"
    );
    let entry: serde_json::Value = serde_json::from_str(line)
        .unwrap_or_else(|e| panic!("repetition-stops.log line must be JSON, got {line:?}: {e}"));
    assert_eq!(
        entry.get("rule").and_then(|v| v.as_str()),
        Some("reasoning_paragraph_near_duplicate"),
        "JSONL must record rule reasoning_paragraph_near_duplicate, got {entry}"
    );
    assert_eq!(
        entry.get("paragraph_count").and_then(|v| v.as_u64()),
        Some(4),
        "JSONL must record paragraph_count 4 for four paraphrases, got {entry}"
    );
    let highest = entry
        .get("highest_similarity")
        .and_then(|v| v.as_f64())
        .unwrap_or_else(|| panic!("JSONL must record highest_similarity as a number, got {entry}"));
    assert!(
        highest.is_finite() && highest > 0.0,
        "highest_similarity must be a positive finite number, got {highest} in {entry}"
    );
}
