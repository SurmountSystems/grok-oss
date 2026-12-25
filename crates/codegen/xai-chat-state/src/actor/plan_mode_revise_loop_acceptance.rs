//! C acceptance: a simulated 3-hour plan-mode Revise loop stays under 60% of
//! the sampling window, with auto-compact gaps above 60 minutes.
//!
//! This is a fake-clock occupancy loop, not a wall-clock sleep. Each cycle
//! injects `exit_plan_mode` Revise/Comment tool results in one user turn,
//! then applies the same request-copy prune + elide a turn request uses.

use std::num::NonZeroU64;
use std::time::Duration;

use xai_grok_compaction::DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT;
use xai_grok_sampling_types::{ConversationItem, ToolCall, rs};
use xai_token_estimation::{exceeds_threshold, usage_percentage};

use super::prune::{prune_conversation, should_prune};
use super::prune_elide::elide_plan_args_and_reasoning;
use super::state::estimate_conversation_tokens;
use crate::types::PruningConfig;

/// Operator session compact starts were 250.9K-271.3K at 98-100%.
const SAMPLING_WINDOW: u64 = 256_000;
/// Strictly under 60% of [`SAMPLING_WINDOW`].
const SIXTY_PERCENT_TOKENS: u64 = SAMPLING_WINDOW * 60 / 100;
const LOOP_DURATION: Duration = Duration::from_secs(3 * 60 * 60);
const REVISE_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MIN_COMPACTION_GAP: Duration = Duration::from_secs(60 * 60);
const SESSION_PLAN: &str = "/tmp/session/plan.md";
/// Bulky plan body (~10k tokens at bytes/4) so unpruned occupancy exceeds 60%.
const PLAN_BODY_CHARS: usize = 40_000;
const REASONING_CHARS: usize = 8_000;
/// Packed rules baseline at the C5 64 KiB cap (bytes/4 ≈ 16_384 tokens).
const RULES_BLOCK_CHARS: usize = 64 * 1024;

struct FakeClock {
    elapsed: Duration,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            elapsed: Duration::ZERO,
        }
    }

    fn advance(&mut self, step: Duration) {
        self.elapsed = self.elapsed.saturating_add(step);
    }
}

struct CompactEvent {
    at: Duration,
    tokens_after: u64,
}

struct LoopOutcome {
    tokens_after: u64,
    max_unpruned: u64,
    compactions: Vec<CompactEvent>,
}

fn tool_call(id: &str, name: &str, arguments: impl Into<String>) -> ToolCall {
    ToolCall {
        id: std::sync::Arc::<str>::from(id),
        name: name.to_string(),
        arguments: std::sync::Arc::<str>::from(arguments.into()),
    }
}

fn reasoning(id: &str, text: &str) -> ConversationItem {
    ConversationItem::Reasoning(rs::ReasoningItem {
        id: Some(id.to_string()),
        summary: vec![rs::SummaryPart::SummaryText(rs::SummaryTextContent {
            text: text.to_string(),
        })],
        content: None,
        encrypted_content: Some(text.to_string()),
        status: None,
    })
}

fn plan_write_args(body: &str) -> String {
    serde_json::json!({
        "file_path": SESSION_PLAN,
        "content": body,
    })
    .to_string()
}

fn todo_write_args(cycle: u64) -> String {
    serde_json::json!({
        "merge": true,
        "todos": [{
            "id": "plan-step",
            "content": format!("revise cycle {cycle}"),
            "status": "in_progress",
        }],
    })
    .to_string()
}

fn todo_delta_result(cycle: u64) -> String {
    format!("Updated 1 item. Progress: {cycle}/36\n- [in_progress] revise cycle {cycle}")
}

fn exit_plan_result(cycle: u64) -> String {
    if cycle.is_multiple_of(2) {
        serde_json::json!({
            "outcome": "cancelled",
            "feedback": format!("Revise notes for cycle {cycle}: keep latest plan.md and retry."),
        })
        .to_string()
    } else {
        serde_json::json!({
            "outcome": "questions",
            "feedback": format!("Comment on cycle {cycle}: clarify the next prune step."),
        })
        .to_string()
    }
}

fn append_revise_cycle(store: &mut Vec<ConversationItem>, cycle: u64, plan_body: &str) {
    let reasoning_text = "R".repeat(REASONING_CHARS);
    store.push(reasoning(&format!("r{cycle}"), &reasoning_text));
    store.push(ConversationItem::assistant_tool_calls(vec![tool_call(
        &format!("plan{cycle}"),
        "write",
        plan_write_args(plan_body),
    )]));
    store.push(ConversationItem::tool_result(
        format!("plan{cycle}"),
        format!("Wrote {PLAN_BODY_CHARS} bytes to plan.md"),
    ));
    store.push(ConversationItem::assistant_tool_calls(vec![tool_call(
        &format!("todo{cycle}"),
        "todo_write",
        todo_write_args(cycle),
    )]));
    store.push(ConversationItem::tool_result(
        format!("todo{cycle}"),
        todo_delta_result(cycle),
    ));
    store.push(ConversationItem::assistant_tool_calls(vec![tool_call(
        &format!("exit{cycle}"),
        "exit_plan_mode",
        "{}",
    )]));
    store.push(ConversationItem::tool_result(
        format!("exit{cycle}"),
        exit_plan_result(cycle),
    ));
}

/// Same order as `ChatStateActor::prune_items_for_turn_request`.
fn prune_items_for_turn_request(
    mut items: Vec<ConversationItem>,
    total_tokens: u64,
    window: NonZeroU64,
    config: &PruningConfig,
) -> Vec<ConversationItem> {
    if should_prune(total_tokens, window) {
        prune_conversation(&mut items, config);
    }
    elide_plan_args_and_reasoning(&mut items, config);
    items
}

fn compact_remainder(system: ConversationItem, user: ConversationItem) -> Vec<ConversationItem> {
    vec![
        system,
        user,
        ConversationItem::user_meta(
            "Compacted plan-mode history. Latest session plan.md remains on disk.",
        ),
    ]
}

fn simulate_three_hour_revise_loop() -> LoopOutcome {
    let window = NonZeroU64::new(SAMPLING_WINDOW).expect("sampling window is non-zero");
    let config = PruningConfig::default();
    let plan_body = "P".repeat(PLAN_BODY_CHARS);
    let system = ConversationItem::system("S".repeat(RULES_BLOCK_CHARS));
    let user = ConversationItem::user("stay in plan mode and revise until the contract holds");
    let mut store = vec![system.clone(), user.clone()];
    let mut clock = FakeClock::new();
    let mut recorded_usage = estimate_conversation_tokens(&store);
    let mut tokens_after = recorded_usage;
    let mut max_unpruned = recorded_usage;
    let mut compactions = Vec::new();
    let mut cycle = 0_u64;

    while clock.elapsed < LOOP_DURATION {
        cycle = cycle.saturating_add(1);
        append_revise_cycle(&mut store, cycle, &plan_body);
        let unpruned = estimate_conversation_tokens(&store);
        if unpruned > max_unpruned {
            max_unpruned = unpruned;
        }

        let request = prune_items_for_turn_request(store.clone(), recorded_usage, window, &config);
        let occupancy = estimate_conversation_tokens(&request);

        if exceeds_threshold(
            occupancy,
            SAMPLING_WINDOW,
            DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
        ) {
            store = compact_remainder(system.clone(), user.clone());
            tokens_after = estimate_conversation_tokens(&store);
            recorded_usage = tokens_after;
            compactions.push(CompactEvent {
                at: clock.elapsed,
                tokens_after,
            });
        } else {
            tokens_after = occupancy;
            recorded_usage = occupancy;
        }

        clock.advance(REVISE_INTERVAL);
    }

    LoopOutcome {
        tokens_after,
        max_unpruned,
        compactions,
    }
}

/// One user turn spanning a simulated 3-hour Revise/Comment loop stays under
/// 60% of the sampling window. Auto-compact timestamps are more than 60
/// minutes apart (zero or one compact in 180 minutes also satisfies that).
#[test]
fn plan_mode_three_hour_revise_loop_stays_under_sixty_percent_with_compaction_gaps_above_sixty_minutes()
 {
    let outcome = simulate_three_hour_revise_loop();

    assert!(
        outcome.max_unpruned >= SIXTY_PERCENT_TOKENS,
        "fixture must be heavy enough that the unpruned store reaches 60% of the sampling window; max_unpruned={} sixty_percent={SIXTY_PERCENT_TOKENS} window={SAMPLING_WINDOW}",
        outcome.max_unpruned
    );

    assert!(
        !exceeds_threshold(outcome.tokens_after, SAMPLING_WINDOW, 60),
        "tokens_after {} must stay under 60% of sampling window {SAMPLING_WINDOW} (60% = {SIXTY_PERCENT_TOKENS} tokens, occupancy was {}%)",
        outcome.tokens_after,
        usage_percentage(outcome.tokens_after, SAMPLING_WINDOW)
    );

    for event in &outcome.compactions {
        assert!(
            !exceeds_threshold(event.tokens_after, SAMPLING_WINDOW, 60),
            "compact tokens_after {} at {:?} must stay under 60% of {SAMPLING_WINDOW}",
            event.tokens_after,
            event.at
        );
    }

    let mut prev_at: Option<Duration> = None;
    for event in &outcome.compactions {
        if let Some(prev) = prev_at {
            let gap = event.at.saturating_sub(prev);
            assert!(
                gap > MIN_COMPACTION_GAP,
                "compaction gap {:?} must be above 60 minutes (prev={prev:?}, next={:?})",
                gap,
                event.at
            );
        }
        prev_at = Some(event.at);
    }
}
