//! Completed-wake continue that waited for terminal publication is Accepted.
//!
//! `wake.rs` parks that send in `pending_wakes` while `terminal_published`
//! is false (`wake_tests.rs:157-208`). Publish replays into Start and parks
//! the ChannelBackend oneshot in `spawn_ready`. skip-21
//! `observers_pre_start_continue_must_not_accept` is TestCompletionData
//! plus `has_initial_continue` without skip-10, so send-path Accept does
//! not run here. After-select observer then `NotActiveOrFinalizing` that
//! oneshot before Started. This helper answers Accepted on the publication
//! path after replay, before that observer. Observers pre-start never
//! waits on `pending_wakes` for publish (`wake_tests.rs:425-428`) and stays
//! `NotActiveOrFinalizing`. skip-21 send-path Accept-without-skip-10 is
//! unchanged. Must-stay `completed_agent_message_wakes_same_id_and_queues_next_turn`
//! is already-published send-path Started `acknowledge_initial`. Ordinary
//! Ok still `begin_terminalization` (20:35). Failed-wake hold stays the
//! 18:00 three-set. Do not skip-8/9/13. Do not arm skip-10
//! `admit_continue_on_finish`. Bound stays 45s.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::ActiveAgentMessageOutcome;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Replay parked wakes now that terminal is published, then Accept the
    /// ChannelBackend continue that waited on that publish. Queued
    /// concurrent-limit, 18:00 teardown, and never-started unpublished stay
    /// parked / NotActive. Granted-legacy after-publish stays on
    /// `pending_wakes` (`[2]`) and has no `spawn_ready` row.
    pub(super) fn admit_completed_wake_continue_after_terminal_publication(
        &mut self,
        subagent_id: String,
    ) {
        self.replay_root_wake_keeps_the_incarnation_granted_senders_hold(subagent_id.clone());
        self.answer_terminal_publication_wait_continue(&subagent_id);
    }

    /// `spawn_ready.take` + `reply(Accepted)` of the continue replay just
    /// parked. Not skip-21 `answer_channel_backend_continue_before_observer`
    /// (that helper returns on TestCompletionData observers-pre-start).
    /// Not `admit_continue_oneshot_after_send` (that drain-waits skip-10).
    fn answer_terminal_publication_wait_continue(&mut self, subagent_id: &str) {
        if self.queued.contains_id(subagent_id) {
            return;
        }
        if self.failed_wake_runner_still_tearing_down(subagent_id) {
            return;
        }
        if self.never_started_unpublished_prior(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
        {
            return;
        }
        if !self.spawn_ready.has_initial_continue(subagent_id) {
            return;
        }
        for parked in self.spawn_ready.take(subagent_id) {
            let message_id = parked
                .initial_message_id
                .clone()
                .unwrap_or_else(|| format!("parent-agent-message-{}", uuid::Uuid::now_v7()));
            parked.reply(ActiveAgentMessageOutcome::Accepted { message_id });
        }
    }
}
