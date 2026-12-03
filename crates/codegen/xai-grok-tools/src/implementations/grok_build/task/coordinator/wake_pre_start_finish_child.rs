//! Finish-child of a failed pre-start wake keeps the restored snapshot.
//!
//! `restore_taken_wake_snapshot` (`wake_abort.rs`) drops the displaced
//! snapshot and does not call `restore_displaced_completion`, so that
//! module's after-insert take never runs on this path. Call this helper
//! at the existing finish-child restore site. Do not take `spawn_ready`
//! at restore start (rollback-4). Do not `handle_resolved_send` a Wake:
//! that `completed.remove` + `start_child` replaces the activation child
//! with a killed/new run (rollback-2 re-park). rollback-8
//! `restore_displaced_completion` took `spawn_ready` at restore start and
//! `answer_rollback_parked_continues` took it again while `draining_wake_id`
//! matched, so a restore that ran with the named `begin()` row already
//! parked filled that oneshot and
//! `pre_start_wake_rollback_keeps_the_activation_disposition` panics
//! `"killed"` at `agent_targets_tests.rs:331`. After-insert take is only
//! when this id is not still live, so that oneshot stays parked through
//! `try_recv` and a finished restore still delivers `NotActiveOrFinalizing`
//! for `response_outcome` (`active_message_tests.rs:370`). This finish-child
//! helper answers that oneshot only after `restore_taken_wake_snapshot` put
//! the prior Completed back. Restore start does not take. A later `begin()`
//! must read that restored `wake_eligible` (killed stays ineligible;
//! setup_failure can park). `finish_child` already delivered the runner
//! result, so `drop_live_run_id` is the runner-return release of the 18:00
//! three-set, not 17:17 idle-return: leaving `live_run_ids` set re-notes
//! hold on the retry send and paints setup_failure as killed
//! (`agent_targets_tests.rs:375`). Ordinary Ok completed runs still
//! `begin_terminalization` (20:35). This module does not send those runs
//! through restore (19:54 hang). Failed-wake hold stays the 18:00 three-set
//! until that runner-return drop.

use super::SubagentCoordinator;
use super::wake::ResolvedSend;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::ActiveAgentMessageOutcome;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Unpublished parks must not resolve `Wake` and re-park. Put the
    /// caller's `wake_eligible` back afterward. Do not
    /// `handle_resolved_send` a Wake. Empty `pending_wakes` does not take
    /// `wake_eligible`: a false that is never written back turns
    /// setup_failure into killed for the later `begin()`.
    fn answer_ineligible_pending_wakes(&mut self, id: &str) {
        let parked = self.pending_wakes.remove(id).unwrap_or_default();
        if parked.is_empty() {
            return;
        }
        let prior_eligible = self.completed.get(id).map(|child| child.wake_eligible);
        if let Some(child) = self.completed.get_mut(id) {
            child.wake_eligible = false;
        }
        for pending in parked {
            let outcome = if self.completed.contains_key(id) {
                let (decision, _) = self.resolve_active_message_target(
                    &pending.ingress.request,
                    Some(&pending.incarnation),
                );
                match decision {
                    ResolvedSend::Fail(outcome) => outcome,
                    _ => ActiveAgentMessageOutcome::NotActiveOrFinalizing,
                }
            } else {
                ActiveAgentMessageOutcome::NotActiveOrFinalizing
            };
            let _ = pending.ingress.request.respond_to.send(outcome);
        }
        if let (Some(eligible), Some(child)) = (prior_eligible, self.completed.get_mut(id)) {
            child.wake_eligible = eligible;
        }
    }

    /// Named `begin()` oneshot lives on this id's `spawn_ready` row after a
    /// published wake. `reject_spawn_ready_ids` skips that row while
    /// `draining_wake_id` matches. Skip-metadata stays parked for admit.
    /// Take this id only, after the prior Completed is already back, and
    /// `reply` `NotActiveOrFinalizing`. That is not restore start and not
    /// `handle_resolved_send` of a Wake.
    fn reject_failed_pre_start_parked_continue(&mut self, id: &str) {
        if self.skipped_metadata_wake_ids.contains(id) {
            return;
        }
        if self.draining_wake_id.as_deref() == Some(id) {
            self.draining_wake_id = None;
        }
        for parked in self.spawn_ready.take(id) {
            parked.reply(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
        }
    }

    /// After `restore_taken_wake_snapshot` put the prior Completed back:
    /// ineligible-resolve `pending_wakes` without `handle_resolved_send`.
    /// Then answer this id's parked `begin()` continue. Restore start did
    /// not take. The restored `wake_eligible` is the activation disposition
    /// a later `begin()` reads. `drop_live_run_id` is runner-return of the
    /// 18:00 three-set (`finish_child` already has the result), not 17:17.
    /// Skip-metadata keeps the live id for admit.
    pub(super) fn answer_failed_pre_start_wake_continue(&mut self, id: &str) {
        self.answer_ineligible_pending_wakes(id);
        self.reject_failed_pre_start_parked_continue(id);
        if !self.skipped_metadata_wake_ids.contains(id) {
            self.drop_live_run_id(id);
        }
    }

    /// `restore_displaced_completion` insert and age-floor path. Always
    /// answer `pending_wakes` so that path cannot `Wake` and re-park. Do
    /// not take `spawn_ready` at restore start. After those parks, deliver
    /// this id's parked `begin()` continue only when the id is not still
    /// live: a take while `pending` or `active` still holds the child fills
    /// the named `begin()` oneshot as killed (rollback-8 `"killed"` at
    /// `agent_targets_tests.rs:331`) and steals skip-admit continues
    /// (rollback-7 refill hang). `reject_spawn_ready_ids` still skips while
    /// `draining_wake_id` matches, so a finished restore must `take` this
    /// id itself or `response_outcome` waits out `TEST_WAIT`
    /// (`Elapsed(())` at `active_message_tests.rs:370`). Finish-child of a
    /// failed pre-start wake still answers from
    /// `answer_failed_pre_start_wake_continue` after
    /// `restore_taken_wake_snapshot`. Skip-metadata keeps the row for admit.
    /// This is not `drop_live_run_id`: runner-return of the 18:00 three-set
    /// stays on the finish-child helper.
    pub(super) fn answer_rollback_parked_continues(&mut self, id: &str) {
        self.answer_ineligible_pending_wakes(id);
        if self.pending.contains_key(id) || self.active.contains_key(id) {
            return;
        }
        self.reject_failed_pre_start_parked_continue(id);
    }
}
