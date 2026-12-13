//! Paraphrased-paragraph loop on the reasoning channel.
//! Wired from `stream/mod.rs` as `reasoning_paragraph_loop`.
//!
//! Exact-repeat and smear stay on [`WINDOW_CHARS`]. Reasoning paragraphs use a
//! separate 4096-byte window, split on blank lines. The trip is Jaccard on
//! lowercased word 3-grams after collapsing whitespace. Four consecutive
//! near-duplicates trip. The hook belongs in
//! [`StreamRepetitionGuard::is_looping`] for [`SamplingChannel::Reasoning`]
//! only, not inside [`is_repetitive`].

use super::*;
use crate::events::SamplingChannel;
use xai_grok_sampling_types::SamplingError;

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

/// A few distinct reasoning paragraphs that share an opener must not stop.
#[test]
fn distinct_reasoning_paragraphs_with_shared_opener_do_not_stop() {
    const OPENER: &str = "The persist crate tests ";
    assert!(
        OPENER.len() < SMEAR_BLOCK_CHARS,
        "shared opener must stay under the 64-byte smear window, got {}",
        OPENER.len()
    );

    let paras = [
        "The persist crate tests still sit at occupancy forty nine and HostKernel stays closed so the builder slot is the only remote Lean.",
        "The persist crate tests name the Unix lock on the login auth file as file lock and do not add fields to the nested attempt info.",
        "The persist crate tests keep included SuperGrok period limits distinct from SuperGrok dollar credits and from console team prepaid.",
    ];
    for para in paras {
        assert!(
            para.starts_with(OPENER),
            "each distinct paragraph must share the opener {OPENER:?}, got {para}"
        );
        assert!(!para.contains("\n\n"), "each paragraph is one unit");
    }
    let mut tails = paras.iter().map(|p| p.strip_prefix(OPENER).unwrap_or(p));
    let tail_a = tails
        .next()
        .expect("distinct fixture has a first paragraph");
    let tail_b = tails
        .next()
        .expect("distinct fixture has a second paragraph");
    let tail_c = tails
        .next()
        .expect("distinct fixture has a third paragraph");
    assert_ne!(tail_a, tail_b);
    assert_ne!(tail_a, tail_c);
    assert_ne!(tail_b, tail_c);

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
        "a few distinct reasoning paragraphs that share an opener must not stop"
    );
    assert!(
        !guard.is_looping(SamplingChannel::Text),
        "output channel stays quiet"
    );
}
