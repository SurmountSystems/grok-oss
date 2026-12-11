//! Group 1 contracts for plan-mode 200K+ compact remainder and the 60-minute
//! auto-compact regrowth gap. Window 256000. Sixty percent is 153600. Fire
//! threshold stays [`DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT`] (95). D8's 20%
//! add-on on an 88K floor does not block 95/98 and is not a looser fire
//! threshold. Fixture occupancy starts at 250900, not 16384 packed-start.
//! Production prune is `elide_plan_args` only (`elide_old_reasoning` is
//! test-only). Gap is 60 minutes. Hard overflow still fires inside that gap.

use super::super::support::create_test_actor;
use crate::extensions::notification::SessionUpdate as XaiSessionUpdate;
use crate::sampling::{ConversationItem, ToolCall, synthesized_reasoning_item};
use crate::session::helpers::compaction_context::to_system_reminder_sync;
use crate::session::persistence::PersistenceMsg;
use crate::session::storage::SessionUpdate;
use crate::util::config::DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT;
use std::collections::BTreeSet;
use std::time::Duration;
use xai_chat_state::compaction_utils::{
    COMPACT_RESEED_MAX_TOKENS, CompactedHistoryInput, CompactionInputs, CompactionStateContext,
    build_compacted_history, sanitize_compacted_history,
};

const CONTEXT_WINDOW: u64 = 256_000;
const SIXTY_PERCENT_TOKENS: u64 = 153_600;
const START_TOKENS: u64 = 250_900;
const HARD_OVERFLOW_TOKENS: u64 = 256_001;
const EXPECTED_THRESHOLD_PERCENT: u8 = 95;
const REGROWTH_GAP: Duration = Duration::from_secs(60 * 60);
const USER_INFO_BYTES: usize = 207_381;
const LAST_USER_QUERY: &str = "Revise the plan for 200k compact remainder";
const OLDER_REASONING_KEEP: &str = "older-reasoning-keep";
const NEWER_REASONING_KEEP: &str = "newer-reasoning-keep";
const TEST_ONLY_ELIDE_PLACEHOLDER: &str = "[old reasoning omitted]";
const GAP_DEFER_SESSION_UPDATE: &str = "auto_compact_deferred_regrowth_gap";

fn remainder_text_contains(remainder: &[ConversationItem], needle: &str) -> bool {
    remainder
        .iter()
        .any(|item| item.text_content().contains(needle))
}

fn count_gap_defer_notices(
    persistence_rx: &mut tokio::sync::mpsc::UnboundedReceiver<PersistenceMsg>,
) -> usize {
    let mut deferred = 0usize;
    while let Ok(msg) = persistence_rx.try_recv() {
        let PersistenceMsg::Update(SessionUpdate::Xai(notif)) = msg else {
            continue;
        };
        let Ok(value) = serde_json::to_value(&notif.update) else {
            continue;
        };
        if value.get("sessionUpdate").and_then(|tag| tag.as_str()) == Some(GAP_DEFER_SESSION_UPDATE)
        {
            deferred += 1;
        }
        assert!(
            !matches!(notif.update, XaiSessionUpdate::AutoCompactStarted { .. }),
            "gap defer must not emit AutoCompactStarted"
        );
    }
    deferred
}

/// Production remainder: last user query, project instructions, compact
/// summary, system reminder, and the 207381-byte user_info prefix. Prune path
/// is `elide_plan_args` only.
async fn production_compact_remainder() -> Vec<ConversationItem> {
    let user_info = format!("<user_info>\n{}\n</user_info>", "R".repeat(USER_INFO_BYTES));
    let project_instructions = "Follow AGENTS.md. ".repeat(200);
    let last_user = ConversationItem::user(format!(
        "{user_info}\n\n<user_query>\n{LAST_USER_QUERY}\n</user_query>"
    ));
    let pre_compact = vec![
        ConversationItem::system("You are Grok."),
        last_user,
        ConversationItem::Reasoning(synthesized_reasoning_item(OLDER_REASONING_KEEP)),
        ConversationItem::assistant_tool_calls(vec![ToolCall {
            id: "call-plan".into(),
            name: "exit_plan_mode".into(),
            arguments: r#"{"response":"Revise"}"#.into(),
        }]),
        ConversationItem::tool_result("call-plan", "plan.md"),
        ConversationItem::assistant("working"),
    ];
    let compact_ctx = CompactionStateContext::build(
        &pre_compact,
        CompactionInputs {
            destination_project_instructions: Some(project_instructions.clone()),
            agent_edited_paths: BTreeSet::from(["plan.md".to_string()]),
            ..CompactionInputs::default()
        },
    )
    .await
    .for_compaction();
    let system_reminder = to_system_reminder_sync(&compact_ctx, &[], &[], None, None, None);
    let remainder = build_compacted_history(CompactedHistoryInput {
        system_message: ConversationItem::system("You are Grok."),
        user_message_prefix: user_info,
        agents_md_reminder: Some(project_instructions),
        state_context: &compact_ctx,
        compaction_summary: "Plan mode remainder. ".repeat(50),
        system_reminder,
        summary_before_recent: false,
        transcript_hint: None,
        summary_count: 1,
    });
    sanitize_compacted_history(remainder).items
}

async fn actor_after_production_compact() -> (
    super::super::SessionActor,
    tokio::sync::mpsc::UnboundedReceiver<PersistenceMsg>,
    Vec<ConversationItem>,
    u64,
) {
    assert_eq!(
        DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
        EXPECTED_THRESHOLD_PERCENT
    );
    let (_gateway_tx, _gateway_rx) = tokio::sync::mpsc::unbounded_channel();
    let (persistence_tx, persistence_rx) = tokio::sync::mpsc::unbounded_channel();
    let actor = create_test_actor(
        START_TOKENS,
        CONTEXT_WINDOW,
        DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
        _gateway_tx,
        persistence_tx,
    )
    .await;
    let start = actor.chat_state_handle.get_total_tokens().await;
    assert_eq!(start, START_TOKENS);
    assert!(start > 200_000);
    let remainder = production_compact_remainder().await;
    actor
        .chat_state_handle
        .replace_conversation_for_compaction(remainder.clone());
    actor.chat_state_handle.record_compaction_at(0);
    actor
        .compaction
        .count
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let live = actor.chat_state_handle.get_conversation().await;
    assert_eq!(live.len(), remainder.len());
    let tokens_after = actor.chat_state_handle.get_total_tokens().await;
    let _ = REGROWTH_GAP;
    (actor, persistence_rx, remainder, tokens_after)
}

#[tokio::test(flavor = "current_thread")]
async fn plan_mode_start_at_200k_plus_compacts_to_under_sixty_percent() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _persistence_rx, remainder, tokens_after) =
                actor_after_production_compact().await;
            assert!(
                remainder.len() > 3,
                "production remainder must keep last query, instructions, summary, reminder, and large user_info, got {}",
                remainder.len()
            );
            assert!(remainder_text_contains(&remainder, LAST_USER_QUERY));
            assert!(remainder_text_contains(&remainder, "Follow AGENTS.md."));
            assert!(remainder_text_contains(
                &remainder,
                "This session is being continued from a previous conversation that ran out of context"
            ));
            assert!(remainder_text_contains(&remainder, "<system-reminder>"));
            let user_info_item = remainder
                .iter()
                .find(|item| item.text_content().contains("<user_info>"))
                .expect("production remainder includes user_info prefix");
            let user_info_text = user_info_item.text_content();
            assert!(
                user_info_text.len() >= USER_INFO_BYTES,
                "user_info prefix must stay the 207381-byte production shape, got {}",
                user_info_text.len()
            );
            assert!(
                tokens_after > COMPACT_RESEED_MAX_TOKENS,
                "production remainder occupancy {tokens_after} must exceed the 32768 compact reseed floor"
            );
            assert!(
                tokens_after < SIXTY_PERCENT_TOKENS,
                "production remainder occupancy {tokens_after} must stay under 60% of 256000 (153600)"
            );

            let mut with_reasoning = remainder;
            with_reasoning.push(ConversationItem::Reasoning(synthesized_reasoning_item(
                OLDER_REASONING_KEEP,
            )));
            with_reasoning.push(ConversationItem::Reasoning(synthesized_reasoning_item(
                NEWER_REASONING_KEEP,
            )));
            actor
                .chat_state_handle
                .replace_conversation(with_reasoning);
            let _ = actor.chat_state_handle.get_conversation().await;
            let request = actor
                .chat_state_handle
                .build_request(
                    Vec::new(),
                    None,
                    false,
                    None,
                    "plan-mode-200k".into(),
                    "req-1".into(),
                )
                .await
                .expect("production build_request");
            assert!(
                remainder_text_contains(&request.items, OLDER_REASONING_KEEP),
                "production prune is elide_plan_args only; older reasoning must survive"
            );
            assert!(remainder_text_contains(&request.items, NEWER_REASONING_KEEP));
            assert!(
                !remainder_text_contains(&request.items, TEST_ONLY_ELIDE_PLACEHOLDER),
                "must not take the test-only elide_old_reasoning path"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn auto_compact_does_not_retrigger_inside_regrowth_gap() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _persistence_rx, _remainder, tokens_after) =
                actor_after_production_compact().await;
            assert!(tokens_after < SIXTY_PERCENT_TOKENS);
            actor.chat_state_handle.record_token_usage(START_TOKENS);
            let occupancy = actor.chat_state_handle.get_estimated_total_tokens().await;
            assert_eq!(occupancy, START_TOKENS);
            assert!(
                occupancy * 100 / CONTEXT_WINDOW >= u64::from(EXPECTED_THRESHOLD_PERCENT),
                "regrown occupancy {occupancy} must sit at or above the 95% fire line"
            );
            assert!(!actor.compaction.is_suppressed());
            assert!(!actor.compaction.cancel.is_compact_in_progress());
            let trigger = actor.check_auto_compact_needed().await;
            assert!(
                trigger.is_none(),
                "auto-compact must not retrigger inside the 60-minute regrowth gap"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn auto_compact_hard_overflow_still_fires_inside_the_regrowth_gap() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _persistence_rx, _remainder, tokens_after) =
                actor_after_production_compact().await;
            assert!(tokens_after < SIXTY_PERCENT_TOKENS);
            actor
                .chat_state_handle
                .record_token_usage(HARD_OVERFLOW_TOKENS);
            let occupancy = actor.chat_state_handle.get_estimated_total_tokens().await;
            assert_eq!(occupancy, HARD_OVERFLOW_TOKENS);
            assert!(occupancy > CONTEXT_WINDOW);
            assert!(!actor.compaction.is_suppressed());
            assert!(!actor.compaction.cancel.is_compact_in_progress());
            let overflow = actor.check_preflight_overflow().await;
            assert!(
                overflow.is_some(),
                "hard overflow must still fire inside the 60-minute regrowth gap"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn auto_compact_gap_defer_emits_one_notice() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, mut persistence_rx, _remainder, tokens_after) =
                actor_after_production_compact().await;
            assert!(tokens_after < SIXTY_PERCENT_TOKENS);
            let _ = count_gap_defer_notices(&mut persistence_rx);
            actor.chat_state_handle.record_token_usage(START_TOKENS);
            let occupancy = actor.chat_state_handle.get_estimated_total_tokens().await;
            assert_eq!(occupancy, START_TOKENS);
            assert!(!actor.compaction.is_suppressed());
            assert!(!actor.compaction.cancel.is_compact_in_progress());
            let first = actor.check_auto_compact_needed().await;
            assert!(
                first.is_none(),
                "first 95/98 check inside the 60-minute gap must defer"
            );
            let deferred = count_gap_defer_notices(&mut persistence_rx);
            assert_eq!(
                deferred, 1,
                "gap defer must emit one {GAP_DEFER_SESSION_UPDATE} notice"
            );
            let second = actor.check_auto_compact_needed().await;
            assert!(second.is_none());
            let deferred_again = count_gap_defer_notices(&mut persistence_rx);
            assert_eq!(
                deferred_again, 0,
                "a second check must not emit another notice"
            );
        })
        .await;
}
