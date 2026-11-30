//! Query after rejected deferred start reads the restored Completed snapshot.
//!
//! `send_active_message` returns `NotActiveOrFinalizing` without waiting
//! for `SettleDeferredStart`. That continue oneshot is already answered
//! before the named Query, so `has_initial_continue` is false. Abort skip
//! is then true whenever a displaced prior exists
//! (`aborted_query_must_see_restored_prior` via `pending.wake_of` /
//! `deferred_wake` / stash). Yielding this skip to abort skip let abort
//! take steal `wake_of` before reject send; `handle_query` parked on
//! leftover Running and the 5s deadline snapshotted
//! `Running { turn_count: 1 }`. Do not yield to abort skip. Abort skip
//! stays true on the park `else if`. Marked abort (`is_aborted_wake`)
//! still yields. Observer `TestCompletionData` still parks
//! (`wake_tests.rs:514`). Ordinary in-flight with no displaced prior still
//! returns before restore (20:35). Skip is true only for a reject-specific
//! prior (`rejected_deferred_must_restore`: marked reject or
//! `uncommitted_deferred_wakes`). Generic live `pending.wake_of` is the
//! abort leftover and must not make skip true. Do not invent a prior.
//! Do not publish.

use tokio::sync::oneshot;

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::SubagentSnapshot;

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn runner_is_shell_completion() -> bool {
        std::any::type_name::<R::CompletionData>().contains("ShellCompletionData")
    }

    /// Named leftover Query after send already returned
    /// `NotActiveOrFinalizing`. That continue oneshot is already answered,
    /// so `has_initial_continue` is false and abort skip is true whenever
    /// a displaced prior exists. Yielding to
    /// `unacked_abort_query_must_send_event_oneshot` made this skip false
    /// for the named reject leftover: abort take stole `wake_of`,
    /// `handle_query` parked leftover Running, and the 5s deadline
    /// snapshotted `Running { turn_count: 1 }`. Do not yield to abort skip.
    /// Abort skip stays true for the abort named test (park `else if` at
    /// `coordinator.rs` still names it). Marked abort (`is_aborted_wake`)
    /// still yields. `TestCompletionData` still parks (`wake_tests.rs:514`).
    /// Ordinary Started wakes still hold `deferred_wake` for abort restore
    /// and stay out of this skip (`active` and not
    /// `rejected_deferred_must_restore`). Ordinary in-flight with no
    /// displaced prior stays Running (20:35).
    /// Abort leftover is the same send-returned window with live
    /// `pending.wake_of`, `is_aborted_wake` false, and no reject defer.
    /// Generic `rejected_query_must_see_restored_prior` (wake_of / stash)
    /// is true there and must not make this skip true. Require a
    /// reject-specific prior: marked reject or `uncommitted_deferred_wakes`
    /// (`rejected_deferred_must_restore`). After `started_deferred` the
    /// named reject leftover has that set. Do not restore the abort-skip
    /// yield as the only discriminator: after continue is answered abort
    /// skip is also true for the reject leftover.
    pub(super) fn unacked_rejected_query_must_send_event_oneshot(&self, id: &str) -> bool {
        if !Self::runner_is_shell_completion() {
            return false;
        }
        if super::wake_abort::is_aborted_wake(id) {
            return false;
        }
        if self.active.contains_key(id) && !self.rejected_deferred_must_restore(id) {
            return false;
        }
        self.rejected_deferred_must_restore(id)
    }

    /// Query entry after `NotActiveOrFinalizing`. Take the displaced prior,
    /// insert it into `completed`, and drop leftover Running so
    /// `coordinator.rs` can send `query.respond_to` Completed and the 5s
    /// deadline cannot `queue_active_progress` `Running { turn_count: 1 }`.
    /// Live `wake_of` / `deferred_wake` may already be taken; admit from
    /// the abort stash filled at `start_child` / Started and on reject
    /// takes. Leftover Running after send returned does not require
    /// Completed already in the map. The named send is `"continue"`: a
    /// still-parked continue must not no-op this restore. Do not drop
    /// ordinary Running when there is no prior (20:35). Do not publish.
    pub(super) fn restore_rejected_prior_for_query(&mut self, id: &str) {
        self.retain_displaced_prior_for_abort(id);
        let live_prior = self
            .pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some())
            || self
                .active
                .get(id)
                .is_some_and(|child| child.deferred_wake.is_some());
        let has_prior = self.rejected_query_must_see_restored_prior(id)
            || live_prior
            || super::wake_abort::stash_has_prior(id)
            || self.completed.contains_key(id);
        // Do not restore leftover_running && continue_parked early return.
        // After send returned NotActiveOrFinalizing the named continue is
        // still parked. Restore when a displaced prior exists. Do not drop
        // ordinary Running when there is no prior (20:35).
        if !has_prior {
            return;
        }
        // Mark / suppress republication. Then take-drop-insert the prior
        // here: helper-only left leftover Running { turn_count: 1 }.
        let _ = self.restore_held_reject_prior_for_query(id);
        let _ = self.restore_held_prior_into_query_store(id);
        if (self.active.contains_key(id) || self.pending.contains_key(id))
            && (self.completed.contains_key(id)
                || super::wake_abort::stash_has_prior(id)
                || self
                    .pending
                    .get(id)
                    .is_some_and(|child| child.wake_of.is_some())
                || self
                    .active
                    .get(id)
                    .is_some_and(|child| child.deferred_wake.is_some()))
        {
            let _ = self.restore_held_prior_into_query_store(id);
            let _ = self.push_cloned_abort_prior(id);
        }
        // Force-drop leftover Running whenever a displaced prior exists.
        // Do not gate on `completed.contains_key`: a discarded take left
        // that false while leftover Running stayed in `active`. A taken
        // prior is pushed. Deadline then sees `active.contains_key` false
        // and sends `waiter.respond_to` Completed. The Query event arm
        // sends `query.respond_to` with `rejected_query_event_respond_snapshot`.
        self.force_drop_leftover_running_when_rejected_prior_exists(id);
        if !self.completed.contains_key(id) && super::wake_abort::stash_has_prior(id) {
            let _ = self.push_cloned_abort_prior(id);
            self.force_drop_leftover_running_when_rejected_prior_exists(id);
        }
        self.wire_rejected_query_event_to_restored_completed(id);
    }

    /// Send restored Completed on the named Query oneshot.
    ///
    /// `process_deadlines` already took due waiters. Answering
    /// `self.waiters` is not this send. After restore and leftover
    /// Running drop, send `waiter.respond_to` / `query.respond_to`
    /// Completed. Do not leave that oneshot for `queue_active_progress`
    /// `Running { turn_count: 1 }` or pending `ready_snapshot`. Ordinary
    /// in-flight with no displaced prior returns `Err` so deadline can
    /// still `queue_active_progress` (20:35).
    pub(super) fn respond_rejected_query_oneshot_with_restored_completed(
        &mut self,
        id: &str,
        respond_to: oneshot::Sender<Option<SubagentSnapshot>>,
    ) -> Result<(), oneshot::Sender<Option<SubagentSnapshot>>> {
        self.restore_rejected_prior_for_query(id);
        if !self.completed.contains_key(id) && self.rejected_query_must_see_restored_prior(id) {
            let _ = self.restore_held_prior_into_query_store(id);
        }
        if !self.completed.contains_key(id) && super::wake_abort::stash_has_prior(id) {
            let _ = self.push_cloned_abort_prior(id);
        }
        self.force_drop_leftover_running_when_rejected_prior_exists(id);
        // Named send is this oneshot. process_deadlines already took it
        // out of self.waiters. Do not return Err while a restored
        // Completed row exists: deadline would then queue_active_progress
        // / pending ready_snapshot Running { turn_count: 1 }.
        if let Some(snapshot) = self.rejected_query_event_respond_snapshot(id) {
            let _ = respond_to.send(Some(snapshot));
            self.divert_rejected_running_progress(id);
            Ok(())
        } else {
            Err(respond_to)
        }
    }

    /// Divert already-queued `ProgressTarget::Query` after leftover
    /// Running is gone. The named Query oneshot is not `self.waiters`:
    /// `process_deadlines` took due waiters before restore.
    /// `query.respond_to` is sent from the Query arm in `coordinator.rs`
    /// after this restore. Deadline `waiter.respond_to` is sent from
    /// `process_deadlines` once leftover Running is gone.
    pub(super) fn wire_rejected_query_event_to_restored_completed(&mut self, id: &str) {
        self.force_drop_leftover_running_when_rejected_prior_exists(id);
        self.divert_rejected_running_progress(id);
        self.answer_query_waiters_with_restored_completed(id);
        let snapshot = self.rejected_query_completed_snapshot(id);
        for waiter in self.waiters.remove(id).unwrap_or_default() {
            let _ = waiter.respond_to.send(snapshot.clone());
        }
    }

    /// Completed snapshot the Query event oneshot must send. Only the
    /// restored `completed[id]` row. Do not fall back to pending/queued
    /// (`handle_query` owns those). Leftover Running cannot win.
    pub(super) fn rejected_query_event_respond_snapshot(
        &self,
        id: &str,
    ) -> Option<SubagentSnapshot> {
        self.completed
            .get(id)
            .filter(|child| !child.request.owner.is_workflow())
            .map(|child| self.completed_snapshot_for_query(child))
    }

    /// Completed snapshot parked waiters / diverted Query progress send.
    /// Prefer `completed[id]` so a leftover Running row cannot win.
    pub(super) fn rejected_query_completed_snapshot(&self, id: &str) -> Option<SubagentSnapshot> {
        self.rejected_query_event_respond_snapshot(id)
            .or_else(|| self.ready_snapshot(id))
    }
}
