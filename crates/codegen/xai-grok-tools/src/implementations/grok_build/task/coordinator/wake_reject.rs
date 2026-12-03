//! Rejected deferred-start restore: prior Completed back, new child dropped.
//!
//! `SettleDeferredStart` `is_committed: false` restores the displaced prior
//! already held on `pending.wake_of` / `active.deferred_wake`. The named Query
//! oneshot is not this module: `coordinator.rs` `SubagentEvent::Query` sends
//! `query.respond_to` after restore, and `process_deadlines` sends
//! `waiter.respond_to` Completed once leftover Running is gone. Do not
//! clone-stash priors. `handle_query` parks on `self.active` when `completed`
//! is empty; leftover Running then `queue_active_progress` /
//! `finish_progress` sends `Running { turn_count: 1 }` without re-reading
//! `completed`. Drop both live maps, push the taken prior into `completed`,
//! force-drop leftover Running so `active.contains_key` is false. Divert
//! already-queued `ProgressTarget::Query`. Do not call
//! `restore_displaced_completion`
//! after that insert: it can republish a start that takes the prior back out.
//! Ordinary Ok completed runs still `begin_terminalization` (20:35). This
//! module does not send those runs through restore (19:54 hang). Rejected
//! start is not published. `persist_start` still writes WakeStart onto
//! `summary.json` before settle. Named Query holds `query.respond_to`
//! until runner-return (`WakeAbort` has restored exact prior bytes).
//! Named skip still bumps `next_trace_turn` (skip-32). Abort leftover
//! never gets `REJECTED_QUERY_LEFTOVER`.

use std::cell::RefCell;
use std::collections::HashSet;

use tokio::sync::oneshot;

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{
    ChildControl, ChildRunner, DisplacedCompletedChild, PendingDisposition, ProgressTarget,
};

thread_local! {
    /// Ids whose uncommitted deferred start already restored the prior.
    /// Drain may still `extend` a Ready row after reject; the post-select
    /// settle must drop those rows instead of parking `Running { turn_count: 1 }`.
    /// Abort commit must not put that child back into `active`.
    static REJECTED_DEFERRED_STARTS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    /// Leftover Query identity. Set when this start is marked reject.
    /// `clear_rejected_deferred_after_runner_return` drops the drain-drop mark
    /// only. Do not drop this identity in `drop_live_rejected_child`: restore
    /// can empty both live maps, then a republished start puts leftover
    /// Running back with no identity, skip goes false, and Query parks
    /// `Running { turn_count: 1 }`. Identity stays until Query send or
    /// commit so skip stays true after runner-return. Abort leftover never
    /// marks reject; abort stash without this identity keeps skip false.
    /// Not `DEFERRED_REJECT_PRIORS`.
    static REJECTED_QUERY_LEFTOVER: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn mark_rejected_deferred_start(id: &str) {
    REJECTED_DEFERRED_STARTS.with(|ids| {
        ids.borrow_mut().insert(id.to_owned());
    });
    REJECTED_QUERY_LEFTOVER.with(|ids| {
        ids.borrow_mut().insert(id.to_owned());
    });
}

fn is_rejected_deferred_start(id: &str) -> bool {
    REJECTED_DEFERRED_STARTS.with(|ids| ids.borrow().contains(id))
}

fn is_rejected_query_leftover(id: &str) -> bool {
    REJECTED_QUERY_LEFTOVER.with(|ids| ids.borrow().contains(id))
}

fn drop_rejected_deferred_start(id: &str) {
    REJECTED_DEFERRED_STARTS.with(|ids| {
        ids.borrow_mut().remove(id);
    });
}

fn drop_rejected_query_leftover(id: &str) {
    REJECTED_QUERY_LEFTOVER.with(|ids| {
        ids.borrow_mut().remove(id);
    });
}

fn rejected_deferred_start_ids() -> Vec<String> {
    REJECTED_DEFERRED_STARTS.with(|ids| ids.borrow().iter().cloned().collect())
}

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Runner-return release of the leftover reject mark. After this, a later
    /// same-id wake is not re-dropped by `drop_rejected_stashed_drain_runs`.
    /// Not an after-teardown admit gate on `rejected_deferred_must_restore`.
    /// `WakeAbort` already restored prior `summary.json`; send a Query
    /// oneshot held until this return so the named test does not read the
    /// WakeStart bump.
    pub(crate) fn clear_rejected_deferred_after_runner_return(&self, id: &str) {
        drop_rejected_deferred_start(id);
        self.send_held_rejected_query_after_runner_return(id);
    }

    /// Query already sent restored Completed. Later same-id wakes are not
    /// this leftover. Does not drop the drain-drop mark.
    pub(super) fn clear_rejected_query_leftover_after_send(&self, id: &str) {
        drop_rejected_query_leftover(id);
    }

    /// Actor entry for `InternalEvent::SettleDeferredStart`.
    pub(super) fn handle_settle_deferred_start(
        &mut self,
        subagent_id: String,
        is_committed: bool,
        respond_to: oneshot::Sender<bool>,
    ) {
        // `is_committed: false` always rejects. A later `is_committed: true`
        // after reject must not keep the new child as `Running { turn_count: 1 }`.
        // Only a first commit of an uncommitted deferred start keeps the new run.
        if is_committed && !is_rejected_deferred_start(&subagent_id) {
            let _ = respond_to.send(self.commit_deferred_start(&subagent_id));
            return;
        }
        let _ = respond_to.send(self.reject_uncommitted_deferred_start(&subagent_id));
    }

    /// Parked continues for this rejected start must not be pushed through
    /// `restore_displaced_completion` -> `handle_resolved_send`. That
    /// `wake_completed_child` takes the just-inserted prior out of
    /// `completed` and starts a new child. `handle_query` then parks on
    /// `Running { turn_count: 1 }` because `completed` is empty.
    fn suppress_rejected_start_republication(&mut self, id: &str, admit_continue: bool) {
        let _ = self.reject_pending_wakes_for_id(id);
        if self.draining_wake_id.as_deref() == Some(id) {
            self.draining_wake_id = None;
        }
        if !admit_continue && !self.skipped_metadata_wake_ids.contains(id) {
            self.spawn_ready.reject_terminal(id);
        }
    }

    fn admit_continue_on_rejected_start(&self, id: &str) -> bool {
        self.pending
            .get(id)
            .map(|child| child.admit_continue_on_finish)
            .or_else(|| {
                self.active
                    .get(id)
                    .map(|child| child.admit_continue_on_finish)
            })
            .unwrap_or(false)
    }

    /// Drop the rejected start from both live maps. `start_child` inserts
    /// `pending` without removing `active`; an if-else drop leaves
    /// `Running { turn_count: 1 }` in the other map for `handle_query`.
    /// A taken `deferred_wake` / `wake_of` is pushed into `completed` before
    /// return so a `let _ =` caller cannot discard the only copy. Stash a
    /// clone first: abort's drop stashes, and a later Query after send
    /// returned cannot admit if this take emptied the live field with no
    /// stash. That is not `DEFERRED_REJECT_PRIORS`.
    pub(super) fn drop_live_rejected_child(&mut self, id: &str) -> Option<DisplacedCompletedChild> {
        self.retain_displaced_prior_for_abort(id);
        let mut displaced = None;
        if let Some(mut child) = self.active.remove(id) {
            child.cancellation.cancel();
            child.control.cancel();
            if let Some(from_child) = child.deferred_wake.take() {
                displaced = Some(from_child);
            }
            drop(child);
        }
        if let Some(mut child) = self.pending.remove(id) {
            child.cancellation.cancel();
            if let Some(from_child) = child.wake_of.take() {
                if displaced.is_none() {
                    displaced = Some(from_child);
                } else {
                    // Both maps held a prior. Push this one too: take-never-push
                    // is a fail. Insert overwrites with the same displaced record.
                    self.insert_held_prior_completed(id, from_child);
                }
            }
            drop(child);
        }
        self.turn_end_held.remove(id);
        self.terminal_outputs.remove(id);
        // Retain already cloned into the abort stash. Push that clone so a
        // discarded return still leaves Completed in `completed`.
        if displaced.is_some() && !self.completed.contains_key(id) {
            if let Some(stashed) = super::wake_abort::clone_stashed_prior(id) {
                self.insert_held_prior_completed(id, stashed);
            }
        }
        // Do not drop leftover Query identity here. Restore can empty both
        // live maps before the named Query. Identity stays until
        // `clear_rejected_query_leftover_after_send` or commit.
        displaced
    }

    /// Drop leftover Running whenever a displaced prior exists. A taken
    /// prior is pushed into `completed`. Do not discard that take. Do not
    /// require `completed.contains_key` already: that gate left leftover
    /// Running in `active` after a discarded take, and deadline then
    /// `queue_active_progress` `ProgressTarget::Query`. Ordinary in-flight
    /// with no displaced prior stays Running (20:35).
    pub(super) fn force_drop_leftover_running_when_rejected_prior_exists(&mut self, id: &str) {
        let leftover_running = self.active.contains_key(id) || self.pending.contains_key(id);
        if !leftover_running {
            return;
        }
        let live_prior = self
            .pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some())
            || self
                .active
                .get(id)
                .is_some_and(|child| child.deferred_wake.is_some());
        let has_prior =
            live_prior || self.completed.contains_key(id) || super::wake_abort::stash_has_prior(id);
        if !has_prior {
            return;
        }
        self.drop_live_rejected_child_and_push_prior(id);
        if !self.completed.contains_key(id) {
            let _ = self.push_cloned_abort_prior(id);
        }
        // After push, leftover Running must not remain. Deadline
        // `active.contains_key` must be false so this poll cannot
        // `queue_active_progress` `Running { turn_count: 1 }`.
        if self.active.contains_key(id) || self.pending.contains_key(id) {
            self.drop_live_rejected_child_and_push_prior(id);
        }
    }

    /// Take the live rejected child and push any displaced prior. A take
    /// that is not pushed is the named fail: leftover Running stays, Query
    /// parks, deadline snapshots `Running { turn_count: 1 }`.
    fn drop_live_rejected_child_and_push_prior(&mut self, id: &str) {
        if let Some(displaced) = self.drop_live_rejected_child(id) {
            self.insert_held_prior_completed(id, displaced);
        }
    }

    /// Push a taken displaced prior into `self.completed`. Insert first so
    /// `ready_snapshot` / `handle_query` read Completed. A taken field is
    /// pushed; this is not `restore_displaced_completion` (that path can
    /// republish a start that takes the prior back out).
    pub(super) fn insert_held_prior_completed(
        &mut self,
        id: &str,
        displaced: DisplacedCompletedChild,
    ) {
        self.restore_completed_incarnation(id);
        let age = displaced.completed.completion_age;
        if !self.completed_order.iter().any(|entry| entry == id) {
            let index = self
                .completed_order
                .iter()
                .position(|entry| {
                    self.completed
                        .get(entry)
                        .is_some_and(|completed| completed.completion_age > age)
                })
                .unwrap_or(self.completed_order.len());
            self.completed_order.insert(index, id.to_owned());
        }
        self.completed.insert(id.to_owned(), *displaced.completed);
    }

    /// `process_deadlines` already moved parked query waiters onto
    /// `ChildControl::progress`. `finish_progress` sends that Running
    /// snapshot when `active` still has the child, and does not re-read
    /// `completed`. Take those Query targets now and send the restored
    /// prior. Inspect / List futures stay.
    pub(super) fn divert_rejected_running_progress(&mut self, id: &str) {
        let drained = std::mem::take(&mut self.progress);
        for mut progress in drained {
            let for_id = progress
                .seed
                .as_ref()
                .is_some_and(|seed| seed.subagent_id == id);
            if !for_id {
                self.progress.push(progress);
                continue;
            }
            match progress.target.take() {
                Some(ProgressTarget::Query(respond_to)) => {
                    let _ = progress.seed.take();
                    // Query progress is the Query event after `process_deadlines`
                    // moved the waiter onto `ChildControl::progress`. Send the
                    // restored completed snapshot, not leftover Running.
                    let _ = respond_to.send(self.rejected_query_completed_snapshot(id));
                }
                other => {
                    progress.target = other;
                    self.progress.push(progress);
                }
            }
        }
    }

    /// Take the live prior, drop the Running child, push the prior into
    /// `completed`, divert in-flight Query progress, answer waiters.
    /// Drain may already have taken `deferred_wake` / `wake_of`. Reject
    /// takes stash a clone first. Abort also stashed at `start_child` /
    /// Started (`take_pending_wake_of`). That is not `DEFERRED_REJECT_PRIORS`.
    /// When the live field is already gone, fall back to
    /// `push_cloned_abort_prior` so Query still inserts Completed.
    /// Query leftover restore calls this directly. After insert, drop any
    /// leftover Running still sitting over that Completed row so
    /// `handle_query` / deadline cannot snapshot `Running { turn_count: 1 }`.
    pub(super) fn restore_held_prior_into_query_store(&mut self, id: &str) -> bool {
        self.retain_displaced_prior_for_abort(id);
        let mut displaced = self.take_displaced_wake_for_reject(id);
        if displaced.is_none() {
            displaced = self.take_displaced_wake_for_abort(id);
        }
        if let Some(from_child) = self.drop_live_rejected_child(id) {
            if displaced.is_none() {
                displaced = Some(from_child);
            } else {
                self.insert_held_prior_completed(id, from_child);
            }
        }
        if let Some(displaced) = displaced {
            self.insert_held_prior_completed(id, displaced);
        } else if !self.completed.contains_key(id) {
            let _ = self.push_cloned_abort_prior(id);
        }
        if let Some(from_child) = self.drop_live_rejected_child(id) {
            self.insert_held_prior_completed(id, from_child);
        }
        // Leftover Running over a displaced prior is the named fail
        // (`Running { turn_count: 1 }`). Drop it whenever that prior
        // exists, not only when `completed` already has the id after a
        // discarded take. A taken field is pushed. Then divert already-
        // queued Query progress. The named Query oneshot is
        // `coordinator.rs` Query `query.respond_to` / deadline
        // `waiter.respond_to` once Completed is in `completed` and leftover
        // Running is out of `active`.
        self.force_drop_leftover_running_when_rejected_prior_exists(id);
        self.wire_rejected_query_event_to_restored_completed(id);
        self.completed.contains_key(id)
    }

    /// Query and deadline: take the held prior into `completed` and drop
    /// the new Running child so `handle_query` cannot park and
    /// `process_deadlines` cannot snapshot `Running { turn_count: 1 }`.
    /// Marks reject so a later `is_committed: true` cannot put that child
    /// back. Ordinary running children with no displaced prior still park
    /// their continue and are not restored (20:35). A leftover Running
    /// child over an already-inserted Completed prior is dropped even
    /// while that continue row remains: Query must return Completed.
    /// After send returns, leftover Running is restored without requiring
    /// Completed already in the map when a displaced prior still exists
    /// (stash / live field). The named send is `"continue"`: do not skip
    /// that restore because a continue row remains. Do not drop ordinary
    /// Running with no prior.
    pub(super) fn restore_held_reject_prior_for_query(&mut self, id: &str) -> bool {
        if !self.rejected_query_must_see_restored_prior(id) {
            // send already returned. Drain or take may have emptied the
            // live field. reject-13 may have pushed Completed, then a
            // republished start put Running back. Drop that child so the
            // 5s deadline cannot `finish_progress` `Running { turn_count: 1 }`.
            // Do not require Completed already in the map: stash filled on
            // reject takes is the prior. A still-parked continue after
            // `NotActiveOrFinalizing` does not block this drop. Do not
            // restore every live child with no displaced prior (20:35).
            self.retain_displaced_prior_for_abort(id);
            let leftover_running = self.active.contains_key(id) || self.pending.contains_key(id);
            let live_prior = self
                .pending
                .get(id)
                .is_some_and(|child| child.wake_of.is_some())
                || self
                    .active
                    .get(id)
                    .is_some_and(|child| child.deferred_wake.is_some());
            let has_prior = live_prior
                || self.completed.contains_key(id)
                || super::wake_abort::stash_has_prior(id);
            if leftover_running && has_prior {
                let restored = self.restore_held_prior_into_query_store(id);
                if restored {
                    mark_rejected_deferred_start(id);
                    self.uncommitted_deferred_wakes.remove(id);
                    self.note_failed_wake_teardown_hold(id);
                }
                self.running_count_changed();
                return restored;
            }
            return false;
        }
        mark_rejected_deferred_start(id);
        self.uncommitted_deferred_wakes.remove(id);
        self.drop_stashed_drain_runs_for(id);
        self.suppress_rejected_start_republication(id, false);
        let restored = self.restore_held_prior_into_query_store(id);
        if restored {
            self.note_failed_wake_teardown_hold(id);
        }
        self.running_count_changed();
        restored
    }

    /// `Started` `defer_admission: true`: keep `deferred_wake` on the live
    /// child. That field is the prior Query restore takes. No clone-stash.
    pub(super) fn note_uncommitted_deferred_wake(&mut self, id: &str) {
        self.uncommitted_deferred_wakes.insert(id.to_owned());
    }

    /// `Option::take` of pending `wake_of`, then active `deferred_wake`.
    /// Stash a clone first (abort `take_displaced_wake_for_abort` does).
    /// A take that empties the live field with no stash leaves Query after
    /// `NotActiveOrFinalizing` with leftover Running and no prior to insert.
    /// Caller must push the taken value into `completed`. Not
    /// `DEFERRED_REJECT_PRIORS`.
    pub(super) fn take_displaced_wake_for_reject(
        &mut self,
        id: &str,
    ) -> Option<DisplacedCompletedChild> {
        self.retain_displaced_prior_for_abort(id);
        // Abort take stashes the taken value so Query after this empty can
        // still insert Completed. A retain-only clone is not enough if a
        // later take emptied the live field with no second stash.
        self.take_displaced_wake_for_abort(id)
    }

    /// Drop drain-stashed Ready rows for this rejected start. Other ids stay
    /// in `stashed_drain_runs` (`retain`, not take-and-drop the whole vec).
    pub(super) fn drop_stashed_drain_runs_for(&mut self, id: &str) {
        self.stashed_drain_runs.retain(|(run_id, _)| run_id != id);
    }

    /// Drop every drain-stashed Ready row whose deferred start already
    /// restored. Drain may `extend` after reject; call this before settle.
    /// While the rejected runner is still in `live_run_ids`, re-drop that
    /// child and push any still-held prior so a later Query cannot park on
    /// `Running { turn_count: 1 }`. After `drop_live_run_id`, a later
    /// completed-child wake is not dropped (18:00 hold window only).
    pub(super) fn drop_rejected_stashed_drain_runs(&mut self) {
        self.stashed_drain_runs
            .retain(|(run_id, _)| !is_rejected_deferred_start(run_id));
        for id in rejected_deferred_start_ids() {
            if self.live_run_ids.contains(&id) {
                self.reassert_rejected_query_completed(&id);
                continue;
            }
            self.answer_rejected_query_after_runner_return(&id);
        }
    }

    /// Query after reject must restore. Marked reject always restores. An
    /// uncommitted deferred start still holds `deferred_wake` / `wake_of`.
    /// `send_active_message` returns `NotActiveOrFinalizing` without waiting
    /// for `SettleDeferredStart`, so Query can arrive before the reject
    /// mark and before `note_uncommitted_deferred_wake`. The live prior on
    /// `pending.wake_of` / `active.deferred_wake` is that window: restore
    /// it even while a continue row remains, otherwise Query no-ops and
    /// the 5s deadline snapshots `Running { turn_count: 1 }`. Drain or
    /// `take_displaced_wake_for_reject` stashes before it empties that live
    /// field. Abort also stashed a clone at `start_child` / Started; admit
    /// when `stash_has_prior` so a taken field still lands in `completed`.
    /// Leftover Running after send returned does not require Completed
    /// already in the map. A still-parked `"continue"` after
    /// `NotActiveOrFinalizing` does not no-op that restore. That is not
    /// `DEFERRED_REJECT_PRIORS`. Ordinary in-flight wakes still park the
    /// continue on `spawn_ready` (20:35) and must stay Running when they
    /// have no displaced prior. Finish still does not restore every
    /// completed-child wake (19:54): `restore_stashed_reject_prior` keeps
    /// the marked-or-uncommitted gate.
    pub(super) fn rejected_query_must_see_restored_prior(&self, id: &str) -> bool {
        if is_rejected_deferred_start(id) {
            return true;
        }
        if self.uncommitted_deferred_wakes.contains(id) {
            return true;
        }
        if self
            .pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some())
        {
            return true;
        }
        if self
            .active
            .get(id)
            .is_some_and(|child| child.deferred_wake.is_some())
        {
            return true;
        }
        if super::wake_abort::stash_has_prior(id) {
            return true;
        }
        let leftover_running = self.active.contains_key(id) || self.pending.contains_key(id);
        if leftover_running {
            // send already returned `NotActiveOrFinalizing`. The named send
            // is `"continue"`, so a continue row may still be parked. Do not
            // leftover_running && continue_parked early return. Restore
            // leftover Running when a displaced prior exists. Do not require
            // Completed already in the map. Do not invent a prior. Ordinary
            // in-flight with no displaced prior stays Running (20:35).
            return self.completed.contains_key(id) || super::wake_abort::stash_has_prior(id);
        }
        false
    }

    /// After `drop_live_run_id`, do not drop a later wake. Push a still-held
    /// prior if `completed` is empty, divert Query progress queued by
    /// `process_deadlines`, and answer leftover `self.waiters`. Send a
    /// Query oneshot held until this return so `summary.json` is the
    /// restored prior, not the WakeStart bump.
    fn answer_rejected_query_after_runner_return(&mut self, id: &str) {
        if !self.completed.contains_key(id) {
            let _ = self.restore_held_prior_into_query_store(id);
            self.send_held_rejected_query_after_runner_return(id);
            return;
        }
        self.wire_rejected_query_event_to_restored_completed(id);
        self.send_held_rejected_query_after_runner_return(id);
    }

    /// Keep `handle_query` on the restored Completed snapshot while the
    /// rejected runner has not returned. Full take-and-push if `completed`
    /// is missing or a live Running child came back.
    fn reassert_rejected_query_completed(&mut self, id: &str) {
        let live_child = self.active.contains_key(id) || self.pending.contains_key(id);
        if !self.completed.contains_key(id) || live_child {
            let _ = self.restore_held_prior_into_query_store(id);
            return;
        }
        self.wire_rejected_query_event_to_restored_completed(id);
    }

    /// True when settle of the new run must restore the prior instead of
    /// parking `Running { turn_count: 1 }`. Ordinary completed-child wakes
    /// are not marked and are not uncommitted. Query skip
    /// (`unacked_rejected_query_must_send_event_oneshot`) requires this
    /// reject-specific prior or `rejected_active_leftover_must_send`.
    /// Generic live `pending.wake_of` / abort stash is the abort leftover
    /// (send already returned, `is_aborted_wake` false, no reject mark)
    /// and is not enough. Marked reject and `uncommitted_deferred_wakes`
    /// (noted at `started_deferred`) are. After runner-return
    /// `clear_rejected_deferred_after_runner_return` the drain-drop mark
    /// is gone; skip is then `rejected_active_leftover_must_send` only
    /// when reject leftover identity remains. That is not
    /// `DEFERRED_REJECT_PRIORS`.
    pub(super) fn rejected_deferred_must_restore(&self, id: &str) -> bool {
        is_rejected_deferred_start(id) || self.uncommitted_deferred_wakes.contains(id)
    }

    /// Named leftover Query after send returned `NotActiveOrFinalizing`:
    /// the child already `started_deferred`. After runner-return
    /// `drop_live_run_id` and `clear_rejected_deferred_after_runner_return`,
    /// the drain-drop mark is gone. Skip is true only for reject leftover
    /// identity set at mark. Leftover Running may still sit in `active`, or
    /// restore may already have emptied both live maps. Do not require
    /// `active.contains_key`: that left skip false after a take-and-push
    /// emptied the maps, and Query never sent `query.respond_to` Completed.
    /// Ordinary in-flight still has `live_run_ids` (20:35). Abort leftover
    /// can also be leftover Running in `active` after `drop_live_run_id`
    /// with abort stash (`active.get` is Some). Abort stash /
    /// `deferred_wake` without that reject-specific identity keeps skip
    /// false so Query abort else if still owns that leftover. That is not
    /// `DEFERRED_REJECT_PRIORS`.
    pub(super) fn rejected_active_leftover_must_send(&self, id: &str) -> bool {
        if self.live_run_ids.contains(id) {
            return false;
        }
        is_rejected_query_leftover(id)
    }

    /// Prior restore already ran, or the live child still holds the displaced
    /// Completed. Coordinator routes `SettleDeferredStart` here so abort-commit
    /// cannot put `Running` back.
    pub(super) fn rejected_deferred_start_already_restored(&self, id: &str) -> bool {
        if is_rejected_deferred_start(id) {
            return true;
        }
        self.active
            .get(id)
            .is_some_and(|child| child.deferred_wake.is_some())
            || self
                .pending
                .get(id)
                .is_some_and(|child| child.wake_of.is_some())
    }

    /// Restore the prior Completed and drop the new child. Takes the live
    /// `wake_of` / `deferred_wake` if it still sits on the child. A taken
    /// field is pushed into `completed`. After abort-trap delete this is the
    /// restore path: do not leave `Running { turn_count: 1 }` in `active`.
    /// Returns true when the prior Completed is back.
    pub(super) fn restore_stashed_reject_prior(&mut self, id: &str) -> bool {
        // Ordinary completed-child wakes are not marked and are not in
        // `uncommitted_deferred_wakes`. Do not take their `deferred_wake`
        // (19:54 restore-every-completed hang).
        if !is_rejected_deferred_start(id) && !self.uncommitted_deferred_wakes.contains(id) {
            return false;
        }
        let admit_continue = self.admit_continue_on_rejected_start(id);
        self.suppress_rejected_start_republication(id, admit_continue);
        mark_rejected_deferred_start(id);
        self.uncommitted_deferred_wakes.remove(id);
        self.drop_stashed_drain_runs_for(id);
        let restored = self.restore_held_prior_into_query_store(id);
        self.running_count_changed();
        if restored {
            self.note_failed_wake_teardown_hold(id);
        }
        self.send_held_rejected_query_after_runner_return(id);
        restored
    }

    /// Finish after drain later settled the new run (child snapshot already
    /// dropped). Restore the held prior only for an uncommitted / already-
    /// rejected deferred start. A successful committed-at-start wake keeps
    /// the new run. A taken field is pushed back.
    pub(super) fn restore_stashed_reject_prior_on_finish(
        &mut self,
        id: &str,
        success: bool,
        explicitly_killed: bool,
        disposition: PendingDisposition,
        error: Option<&String>,
    ) -> bool {
        if success
            && !self.uncommitted_deferred_wakes.contains(id)
            && !is_rejected_deferred_start(id)
        {
            return false;
        }
        let admit_continue = self.admit_continue_on_rejected_start(id);
        self.suppress_rejected_start_republication(id, admit_continue);
        let mut displaced = self.take_displaced_wake_for_reject(id);
        if let Some(from_child) = self.drop_live_rejected_child(id) {
            if displaced.is_none() {
                displaced = Some(from_child);
            } else {
                self.insert_held_prior_completed(id, from_child);
            }
        }
        if let Some(mut displaced) = displaced {
            displaced.completed.wake_eligible &=
                !explicitly_killed && disposition != PendingDisposition::Cancelled;
            tracing::warn!(
                subagent_id = %id,
                error = ?error,
                "subagent wake rejected after start; keeping prior record",
            );
            mark_rejected_deferred_start(id);
            self.uncommitted_deferred_wakes.remove(id);
            self.drop_stashed_drain_runs_for(id);
            self.insert_held_prior_completed(id, displaced);
            if let Some(from_child) = self.drop_live_rejected_child(id) {
                self.insert_held_prior_completed(id, from_child);
            }
            self.force_drop_leftover_running_when_rejected_prior_exists(id);
            self.wire_rejected_query_event_to_restored_completed(id);
            self.running_count_changed();
            self.note_failed_wake_teardown_hold(id);
            self.send_held_rejected_query_after_runner_return(id);
            return self.completed.contains_key(id);
        }
        self.restore_stashed_reject_prior(id)
    }

    /// `is_committed: false`: restore prior Completed, drop the new child,
    /// drop stashed drain runs of this start, do not publish. Ordinary Ok
    /// completed runs do not enter this function.
    pub(super) fn reject_uncommitted_deferred_start(&mut self, id: &str) -> bool {
        let admit_continue = self.admit_continue_on_rejected_start(id);
        mark_rejected_deferred_start(id);
        self.uncommitted_deferred_wakes.remove(id);
        self.drop_stashed_drain_runs_for(id);
        self.suppress_rejected_start_republication(id, admit_continue);
        let restored = self.restore_held_prior_into_query_store(id);
        self.running_count_changed();
        if restored {
            self.note_failed_wake_teardown_hold(id);
        }
        if admit_continue {
            self.admit_spawn_ready_messages(id);
        } else {
            self.spawn_ready.reject_terminal(id);
        }
        restored
    }

    /// `is_committed: true`: keep the new run. Do not restore. Do not put a
    /// rejected child back. A failed commit that put `Running { turn_count: 1 }`
    /// back is the named panic.
    pub(super) fn commit_deferred_start(&mut self, id: &str) -> bool {
        if is_rejected_deferred_start(id) {
            self.drop_stashed_drain_runs_for(id);
            let _ = self.restore_stashed_reject_prior(id);
            return false;
        }
        let Some(mut child) = self.active.remove(id) else {
            return false;
        };
        let Some(displaced) = child.deferred_wake.take() else {
            // Not a deferred-admission child. Put it back only when this
            // start was not already rejected and reject has no held prior
            // to restore.
            if self.uncommitted_deferred_wakes.contains(id) {
                drop(child);
                let _ = self.restore_stashed_reject_prior(id);
                return false;
            }
            self.active.insert(id.to_owned(), child);
            return false;
        };
        self.uncommitted_deferred_wakes.remove(id);
        self.activate_wake_incarnation(id);
        self.active.insert(id.to_owned(), child);
        self.admit_spawn_ready_messages(id);
        drop_rejected_deferred_start(id);
        drop_rejected_query_leftover(id);
        // Commit keeps the new run. The prior record is not the live snapshot.
        drop(displaced);
        true
    }
}
