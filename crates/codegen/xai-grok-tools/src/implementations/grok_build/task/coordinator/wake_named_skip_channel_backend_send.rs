//! ChannelBackend continue send: Accept named skip after skip-10.
//!
//! The three named tests send continue after ordinary spawn and before
//! the second runner. Leftover Active after that spawn cannot distinguish
//! abort leftover (`hold_wake_flush_acks`), reject leftover
//! (`reject_deferred_start_commit`), and named skip
//! (`fail_start_metadata_write` on `wake_ctx`). Path A leftover Active is
//! false. Leftover `"completed output"` is not a Path A true arm. Finish
//! leftover Active so `handle_send` Wakes. Named skip continue Accepts
//! at skip-10 promptly so parent usage ack is not parked on the send
//! oneshot. `persist_start` WakeStart (prior+1 `next_trace_turn`, new
//! parseable `attempt_id`) is observed on Query leftover Completed
//! (skip-33), not here. Abort leftover and reject leftover never note
//! skip-10; the parked continue is `NotActiveOrFinalizing` on the send
//! path, not a 5s Query park.
//! Reject leftover keeps exact prior `summary.json`. Query-time
//! abort/reject marks are not the exclusive gate. skip-24 `started_then_completed_prior` stays
//! `!completed.effective_model_id.is_empty()`. complete_first setup-fail /
//! unpublished stay `NotActiveOrFinalizing`. Do not restore skip-8/9/13.
//! Bound stays 45s. Keep 20:35 and 18:00.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::active_message::ActiveMessageIngress;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Actor send-path for a ChannelBackend continue. Path A is skip-10.
    /// Finish leftover Active so `handle_send` Wakes, then wait for that
    /// note and Accept. Do not wait for `persist_start` WakeStart here:
    /// that parks the live send oneshot past usage ack 45s. Abort leftover
    /// and reject leftover stay `NotActiveOrFinalizing`. Refuse unpublished
    /// complete_first.
    pub(super) fn handle_named_skip_channel_backend_continue_send(
        &mut self,
        id: &str,
        mut ingress: ActiveMessageIngress,
    ) {
        // complete_first is the ready() unpublished row: success, empty
        // model, snapshot `refs/grok/subagents/prior`, output `prior output`,
        // tool_calls 2, turns 1, duration_ms 7. Do not arm that prior: refuse
        // must still NotActive. Finish leftover Active after ordinary spawn
        // so `handle_send` Wakes. Path A is false until skip-10. Leftover
        // `"completed output"` is not a Path A true arm. Abort leftover and
        // reject leftover Wake too; skip-10 never lands, so the parked
        // continue is NotActive on the send path.
        self.complete_named_skip_leftover_still_active(id);
        let named_skip = self.named_skip_channel_backend_continue_must_accept(id);
        if named_skip {
            self.arm_named_skip_channel_backend_continue(id);
            // skip-10 already noted (a later continue after the skipped-
            // metadata wake started). Accept the live ChannelBackend
            // oneshot now. persist_start WakeStart is observed on Query
            // leftover Completed, not on this send oneshot. Dummy
            // `respond_to` is what Wake parks. complete_first unpublished
            // / setup-fail never started and is not named_skip.
            self.accept_named_skip_channel_backend_continue_oneshot(&mut ingress);
        }
        let Some(ingress) = self.refuse_unpublished_continue_before_send(id, ingress) else {
            return;
        };
        self.handle_send_active_message(ingress);
        // Path A leftover Active is false at this send. `handle_send` Wakes
        // a finished leftover and parks the live oneshot in `spawn_ready`.
        // Named skip Accepts only after skip-10. Abort leftover and reject
        // leftover never note skip-10, so the parked continue is NotActive
        // on the send path. Do not arm complete_first.
        if named_skip {
            self.arm_named_skip_channel_backend_continue(id);
        }
        self.answer_channel_backend_continue_after_send(id);
        self.admit_continue_unless_queued_at_concurrent_limit(id);
        self.accept_named_skip_continue_after_skipped_metadata_note_or_not_active(id);
        self.refuse_setup_failure_continue_before_observer(id);
    }
}
