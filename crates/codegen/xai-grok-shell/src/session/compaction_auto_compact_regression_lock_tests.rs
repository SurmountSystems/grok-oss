use super::super::support::create_test_actor;
use super::AutoCompactTriggerInfo;
use crate::extensions::notification::SessionUpdate as XaiSessionUpdate;
use crate::session::persistence::PersistenceMsg;
use crate::session::storage::SessionUpdate;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Operator-measured remainder after a successful AUTO compact (session 01a1c269).
const TOKENS_AFTER: u64 = 88_538;
/// Leftover pre-compact occupancy sample from the same session.
const STALE_PRE_COMPACT_TOKENS: u64 = 250_900;
const CONTEXT_WINDOW: u64 = 256_000;
const THRESHOLD_PERCENT: u8 = 85;

fn context_window() -> std::num::NonZeroU64 {
    std::num::NonZeroU64::new(CONTEXT_WINDOW).expect("test context window is non-zero")
}

/// After compaction completes, live occupancy is `tokens_after`. A leftover
/// pre-compact usage sample still sits above the threshold; the session
/// trigger must read live occupancy and must not fire again.
#[tokio::test(flavor = "current_thread")]
async fn auto_compact_does_not_retrigger_on_stale_usage_after_compaction() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _gateway_rx) = mpsc::unbounded_channel();
            let (persistence_tx, _persistence_rx) = mpsc::unbounded_channel();
            let actor = create_test_actor(
                STALE_PRE_COMPACT_TOKENS,
                CONTEXT_WINDOW,
                THRESHOLD_PERCENT,
                gateway_tx,
                persistence_tx,
            )
            .await;
            assert!(
                actor
                    .should_auto_compact(STALE_PRE_COMPACT_TOKENS, context_window())
                    .is_some(),
                "the stale pre-compact sample is over the auto-compact threshold"
            );
            assert!(
                actor.check_auto_compact_needed().await.is_some(),
                "live occupancy before compact is the pre-compact sample"
            );
            actor.chat_state_handle.record_token_usage(TOKENS_AFTER);
            let live = actor.chat_state_handle.get_total_tokens().await;
            assert_eq!(live, TOKENS_AFTER);
            actor
                .signals_handle()
                .update_context_usage(STALE_PRE_COMPACT_TOKENS, CONTEXT_WINDOW);
            assert!(
                actor.check_auto_compact_needed().await.is_none(),
                "after compact, a stale pre-compact usage sample must not retrigger AUTO"
            );
        })
        .await;
}

/// While a compact already owns the exclusive slot, a second AUTO trigger
/// must not start another compact (no AutoCompactStarted, no second slot).
#[tokio::test(flavor = "current_thread")]
async fn compaction_in_progress_blocks_second_trigger() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _gateway_rx) = mpsc::unbounded_channel();
            let (persistence_tx, mut persistence_rx) = mpsc::unbounded_channel();
            let actor = Arc::new(
                create_test_actor(
                    STALE_PRE_COMPACT_TOKENS,
                    CONTEXT_WINDOW,
                    THRESHOLD_PERCENT,
                    gateway_tx,
                    persistence_tx,
                )
                .await,
            );
            assert!(
                actor.check_auto_compact_needed().await.is_some(),
                "over-threshold occupancy would fire when no compact is running"
            );
            let _in_progress = actor
                .compaction
                .cancel
                .try_begin_compact()
                .expect("first compact owns the slot");
            assert!(
                actor.check_auto_compact_needed().await.is_none(),
                "compaction in progress must not emit a second AUTO trigger"
            );
            actor
                .run_compact_only(
                    AutoCompactTriggerInfo {
                        tokens_used: STALE_PRE_COMPACT_TOKENS,
                        context_window: CONTEXT_WINDOW,
                        percentage: 98,
                        reason_override: None,
                    },
                    false,
                )
                .await
                .expect("second trigger is a no-op, not an error");
            let mut saw_auto_started = false;
            while let Ok(msg) = persistence_rx.try_recv() {
                if let PersistenceMsg::Update(SessionUpdate::Xai(notif)) = msg
                    && matches!(notif.update, XaiSessionUpdate::AutoCompactStarted { .. })
                {
                    saw_auto_started = true;
                }
            }
            assert!(
                !saw_auto_started,
                "a second trigger must not start another compact"
            );
        })
        .await;
}
