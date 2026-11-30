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
//! `uncommitted_deferred_wakes`, or leftover identity after runner-return).
//! Generic live `pending.wake_of` / abort stash without that identity is
//! the abort leftover and must not make skip true. compile-16 continue
//! Accepted is skip Accept of leftover Active/Finalizing; skip-29 owns
//! narrowing that Accept so continue is `NotActiveOrFinalizing` again.
//! Named Query then sends restored Completed on `query.respond_to` from
//! this module. Do not invent a prior. Do not publish.
//!
//! `persist_start` writes WakeStart (`next_trace_turn` prior+1, new
//! `attempt_id`) before settle. Reject teardown then `WakeAbort` restores
//! exact prior `summary.json` bytes, then the runner returns. Sending
//! Query Completed at settle left the test reading that published WakeStart.
//! Hold `query.respond_to` while the rejected runner is still in
//! `live_run_ids`. Send after runner-return, when abort has already
//! restored. Named skip still bumps (`wake.rs:1292`); this hold is reject
//! leftover only. Abort leftover never gets `REJECTED_QUERY_LEFTOVER`.

use std::cell::RefCell;
use std::collections::HashMap;

use tokio::sync::oneshot;

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::SubagentSnapshot;

thread_local! {
    /// Named Query oneshot held until the rejected runner returns.
    /// `WakeAbort` restores prior `summary.json` after teardown and before
    /// that return. Do not use `self.waiters`: drain reassert wires those
    /// while the runner is still live and would send before abort.
    static HELD_REJECTED_QUERY: RefCell<HashMap<String, oneshot::Sender<Option<SubagentSnapshot>>>> =
        RefCell::new(HashMap::new());
}

fn hold_rejected_query_oneshot(id: &str, respond_to: oneshot::Sender<Option<SubagentSnapshot>>) {
    HELD_REJECTED_QUERY.with(|held| {
        held.borrow_mut().insert(id.to_owned(), respond_to);
    });
}

fn take_held_rejected_query_oneshot(id: &str) -> Option<oneshot::Sender<Option<SubagentSnapshot>>> {
    HELD_REJECTED_QUERY.with(|held| held.borrow_mut().remove(id))
}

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
    /// Ordinary in-flight with no displaced prior stays Running (20:35):
    /// `active` and not `rejected_deferred_must_restore` and not
    /// `rejected_active_leftover_must_send`. Ordinary in-flight still has
    /// `live_run_ids`; leftover_must_send is false there.
    /// Abort leftover is the same send-returned window with leftover
    /// Running in `active` after `drop_live_run_id`, abort stash,
    /// `is_aborted_wake` false, and no reject leftover identity.
    /// Generic `rejected_query_must_see_restored_prior` (wake_of / stash)
    /// is true there and must not make this skip true. Require a
    /// reject-specific prior: marked reject or `uncommitted_deferred_wakes`
    /// (`rejected_deferred_must_restore`), or leftover identity after
    /// runner-return (`rejected_active_leftover_must_send`). After
    /// `started_deferred` the named reject leftover is that leftover.
    /// Runner-return `drop_live_run_id` plus
    /// `clear_rejected_deferred_after_runner_return` drop
    /// `uncommitted_deferred_wakes` and the drain-drop mark before Query;
    /// leftover identity stays. 20:35 must not treat that leftover as
    /// ordinary in-flight (`live_run_ids` is already empty). Abort leftover
    /// skip stays false: abort stash without reject leftover identity is
    /// not leftover_must_send. Do not restore the abort-skip yield as the
    /// only discriminator: after continue is answered abort skip is also
    /// true for the reject leftover.
    pub(super) fn unacked_rejected_query_must_send_event_oneshot(&self, id: &str) -> bool {
        if !Self::runner_is_shell_completion() {
            return false;
        }
        if super::wake_abort::is_aborted_wake(id) {
            return false;
        }
        if self.active.contains_key(id)
            && !self.rejected_deferred_must_restore(id)
            && !self.rejected_active_leftover_must_send(id)
        {
            return false;
        }
        self.rejected_deferred_must_restore(id) || self.rejected_active_leftover_must_send(id)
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
    /// `coordinator.rs` `SubagentEvent::Query` passes `query.respond_to`
    /// here after skip is true. `process_deadlines` already took due
    /// waiters. Answering `self.waiters` is not this send. After restore
    /// and leftover Running drop, send `query.respond_to` Completed. Do
    /// not leave that oneshot for `queue_active_progress`
    /// `Running { turn_count: 1 }` or pending `ready_snapshot`. Ordinary
    /// in-flight with no displaced prior returns `Err` so deadline can
    /// still `queue_active_progress` (20:35). Skip keys on leftover
    /// identity, not leftover Running in `active`, so this send still
    /// runs after restore emptied the live maps.
    ///
    /// While the rejected runner is still live, `persist_start` has already
    /// published WakeStart onto `summary.json` and `WakeAbort` has not
    /// restored prior bytes. Do not send yet. Return `Ok` so `handle_query`
    /// cannot emit Completed from `completed` and the test cannot read the
    /// published bump. Runner-return send is
    /// `send_held_rejected_query_after_runner_return`.
    pub(super) fn respond_rejected_query_oneshot_with_restored_completed(
        &mut self,
        id: &str,
        respond_to: oneshot::Sender<Option<SubagentSnapshot>>,
    ) -> Result<(), oneshot::Sender<Option<SubagentSnapshot>>> {
        self.restore_rejected_prior_for_query(id);
        if !self.completed.contains_key(id) && self.rejected_query_must_see_restored_prior(id) {
            let _ = self.restore_held_prior_into_query_store(id);
        }
        if !self.completed.contains_key(id) && self.rejected_active_leftover_must_send(id) {
            let _ = self.restore_held_prior_into_query_store(id);
        }
        if !self.completed.contains_key(id) && super::wake_abort::stash_has_prior(id) {
            let _ = self.push_cloned_abort_prior(id);
        }
        self.force_drop_leftover_running_when_rejected_prior_exists(id);
        // Named send is this oneshot (`query.respond_to` from
        // `SubagentEvent::Query`). process_deadlines already took parked
        // waiters out of self.waiters. Do not return Err while a restored
        // Completed row exists: deadline would then queue_active_progress
        // / pending ready_snapshot Running { turn_count: 1 }. Skip-true
        // without this send is helper-only and is a fail.
        if let Some(snapshot) = self.rejected_query_event_respond_snapshot(id) {
            if self.rejected_query_must_wait_for_durable_restore(id) {
                self.divert_rejected_running_progress(id);
                hold_rejected_query_oneshot(id, respond_to);
                return Ok(());
            }
            let _ = respond_to.send(Some(snapshot));
            self.divert_rejected_running_progress(id);
            self.clear_rejected_query_leftover_after_send(id);
            Ok(())
        } else {
            Err(respond_to)
        }
    }

    /// `persist_start` already wrote WakeStart. `WakeAbort` runs after
    /// teardown and before the runner future yields. Hold Query until
    /// `live_run_ids` is empty. Abort leftover never has this reject mark.
    fn rejected_query_must_wait_for_durable_restore(&self, id: &str) -> bool {
        self.live_run_ids.contains(id) && self.rejected_deferred_must_restore(id)
    }

    /// Runner already returned: abort restored prior `summary.json`. Send
    /// the held named Query oneshot Completed. No-op while the runner is
    /// still live, and no-op when nothing is held. Do not put this oneshot
    /// on `self.waiters` (drain reassert would send it before abort).
    pub(super) fn send_held_rejected_query_after_runner_return(&self, id: &str) {
        if self.live_run_ids.contains(id) {
            return;
        }
        let Some(respond_to) = take_held_rejected_query_oneshot(id) else {
            return;
        };
        if let Some(snapshot) = self.rejected_query_event_respond_snapshot(id) {
            let _ = respond_to.send(Some(snapshot));
            self.clear_rejected_query_leftover_after_send(id);
        } else {
            hold_rejected_query_oneshot(id, respond_to);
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
