//! Compact while L1 waits on subagents: manual, auto (before full), findings.

use super::inline_auto_compact_flow_tests::{create_test_actor, route_compaction_to_mock_server};
use crate::extensions::notification::SessionUpdate as XaiSessionUpdate;
use crate::session::persistence::PersistenceMsg;
use crate::session::storage::SessionUpdate;
use std::sync::Arc;
use tokio::sync::mpsc;
use xai_chat_state::compaction_utils::prepare_conversation_for_summarization;
use xai_grok_sampling_types::ConversationItem;

fn saw_xai_update(
    persistence_rx: &mut mpsc::UnboundedReceiver<PersistenceMsg>,
    want: impl Fn(&XaiSessionUpdate) -> bool,
) -> bool {
    while let Ok(msg) = persistence_rx.try_recv() {
        if let PersistenceMsg::Update(SessionUpdate::Xai(notif)) = msg
            && want(&notif.update)
        {
            return true;
        }
    }
    false
}

/// Compact is allowed at a safe point between tool calls while L1 waits
/// on nested agents. This test calls `run_compact` on that wait path.
#[tokio::test(flavor = "current_thread")]
async fn compact_runs_while_l1_waits_on_subagents() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _gateway_rx) = mpsc::unbounded_channel();
            let (persistence_tx, mut persistence_rx) = mpsc::unbounded_channel();
            let actor =
                Arc::new(create_test_actor(90_000, 100_000, 95, gateway_tx, persistence_tx).await);
            let _server =
                route_compaction_to_mock_server(&actor, "Summary of prior work. ".repeat(30)).await;
            let filler = "x".repeat(8_000);
            actor.chat_state_handle.replace_conversation(vec![
                ConversationItem::system("sys"),
                ConversationItem::user(format!("u0 {filler}")),
                ConversationItem::assistant(format!("a0 {filler}")),
                ConversationItem::user("final query"),
            ]);
            // `replace_conversation` reseeds totals from the items; restore painted occupancy.
            actor.chat_state_handle.record_token_usage(90_000);
            actor.tool_context.blocking_wait_depth.set_depth_for_test(1);
            assert!(
                actor.allows_compact_while_waiting_on_subagents(),
                "compact must be allowed at a safe point between tool calls while L1 waits"
            );
            let result = actor.run_compact().await;
            assert!(
                result.is_ok(),
                "wait-path /compact must succeed: {result:?}"
            );
            assert!(
                saw_xai_update(&mut persistence_rx, |update| {
                    matches!(update, XaiSessionUpdate::AutoCompactCompleted { .. })
                }),
                "run_compact must actually compact while L1 waits on nested agents"
            );
        })
        .await;
}

/// AUTO compact starts from the blocking wait at 90%, before the window is full.
#[tokio::test(flavor = "current_thread")]
async fn auto_compaction_starts_before_the_window_is_full_while_waiting() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _gateway_rx) = mpsc::unbounded_channel();
            let (persistence_tx, mut persistence_rx) = mpsc::unbounded_channel();
            let actor = Arc::new(
                create_test_actor(90_000, 100_000, 95, gateway_tx, persistence_tx).await,
            );
            let _server =
                route_compaction_to_mock_server(&actor, "Summary of prior work. ".repeat(30))
                    .await;
            let filler = "x".repeat(8_000);
            actor.chat_state_handle.replace_conversation(vec![
                ConversationItem::system("sys"),
                ConversationItem::user(format!("u0 {filler}")),
                ConversationItem::assistant(format!("a0 {filler}")),
                ConversationItem::user("final query"),
            ]);
            // `replace_conversation` reseeds totals from the items; restore painted occupancy.
            actor.chat_state_handle.record_token_usage(90_000);
            actor.tool_context.blocking_wait_depth.set_depth_for_test(0);
            assert!(
                actor.check_auto_compact_needed().await.is_none(),
                "90% is below the 95% idle AUTO threshold when L1 is not waiting"
            );
            actor.tool_context.blocking_wait_depth.set_depth_for_test(1);
            let ran = actor
                .maybe_compact_while_waiting_on_subagents()
                .await
                .expect("wait-path AUTO compact");
            assert!(
                ran,
                "AUTO compact must start from the blocking wait at 90%, not only after the window is full"
            );
            assert!(
                saw_xai_update(&mut persistence_rx, |update| {
                    matches!(update, XaiSessionUpdate::AutoCompactStarted { .. })
                }),
                "wait-path AUTO compact must emit AutoCompactStarted before the window is full"
            );
        })
        .await;
}

/// Unsaved findings stay in the compaction summary input. GitHub #296 is
/// the drop of those findings; this test does not close that issue.
const UNSAVED_FINDING_TOKEN_296: &str = "UNSAVED_FINDING_TOKEN_296";

#[test]
fn subagent_compaction_keeps_unsaved_findings() {
    let conversation = vec![
        ConversationItem::system("sys"),
        ConversationItem::user("task"),
        ConversationItem::assistant("partial finding not yet in a report"),
        ConversationItem::tool_result(
            "c1",
            format!("tool body {UNSAVED_FINDING_TOKEN_296} still unsaved"),
        ),
    ];
    let prepared = prepare_conversation_for_summarization(conversation);
    assert!(
        prepared
            .iter()
            .any(|item| matches!(item, ConversationItem::ToolResult(_))),
        "ToolResult items must remain in summarization input, got {prepared:?}"
    );
    let haystack = format!("{prepared:?}");
    assert!(
        haystack.contains(UNSAVED_FINDING_TOKEN_296),
        "unsaved findings in the ToolResult body must reach the compaction summary, got {haystack}"
    );
}
