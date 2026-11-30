//! Abort restore of a displaced Completed snapshot after a failed wake start.
//!
//! Restore happens on later abort (`SettleDeferredStart` `is_committed: false`),
//! not at wake-start drain. `Started` still stores `pending.wake_of` on
//! `ActiveChild.deferred_wake` so abort can take that snapshot. Drain may
//! stash a Ready run and later settle it, which drops `deferred_wake`
//! without restoring. Abort-13 clone-stashed `ABORT_PRIORS` via
//! `take_pending_wake_of` plus `retain_displaced_prior_for_abort`, then
//! clone-inserted from that stash and discarded the live take. Query after
//! persist-start fail still parked on `pending` / `active`; after 5s
//! `process_deadlines` sent Initializing or `Running { turn_count: 1 }`.
//! Last step takes live `wake_of` / `deferred_wake` and inserts that value
//! into `completed` (reject's take-and-push). Stash is only the fallback
//! when drain already dropped the live field. Do not call
//! `restore_displaced_completion` after that insert: that path can return
//! without insert (age floor) or republish a start that takes
//! `"completed output"` back out. Ordinary Ok still `begin_terminalization`.
//! This module does not send every completed run through restore.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tokio::sync::oneshot;

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{
    ChildControl, ChildRecord, ChildRunner, CompletedChild, DisplacedCompletedChild, PendingChild,
    PendingDisposition, ProgressTarget,
};

thread_local! {
    /// Clones of displaced priors for committed-at-start wakes. Filled while
    /// `wake_of` / `deferred_wake` still lives on the child. Taken on abort
    /// if drain later settled the new run and the child left `active`.
    static ABORT_PRIORS: RefCell<HashMap<String, DisplacedCompletedChild>> =
        RefCell::new(HashMap::new());
    /// Ids whose abort already restored the prior Completed snapshot.
    /// A later `is_committed: true` must not put that child back into
    /// `active` as `Running { turn_count: 1 }`.
    static ABORTED_WAKES: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    /// Persist-start fail leftover still pending (retain after `pending.insert`,
    /// Started has not `take_pending_wake_of`). Reject skip reads
    /// `stash_has_prior`; this mark is abort-only so leftover_must_send stays
    /// false. Started (reject leftover) clears it.
    static ABORT_UNACKED_LEFTOVERS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn clone_completed(child: &CompletedChild) -> CompletedChild {
    CompletedChild {
        completion_age: child.completion_age,
        terminal_published: Arc::clone(&child.terminal_published),
        request: child.request.clone(),
        started_at: child.started_at,
        child_session_id: child.child_session_id.clone(),
        persona: child.persona.clone(),
        resumed_from: child.resumed_from.clone(),
        child_cwd: child.child_cwd.clone(),
        worktree_path: child.worktree_path.clone(),
        snapshot_ref: child.snapshot_ref.clone(),
        persisted_output_ref: child.persisted_output_ref.clone(),
        effective_model_id: child.effective_model_id.clone(),
        agent_address: child.agent_address.clone(),
        spawner_session_id: child.spawner_session_id.clone(),
        wake_eligible: child.wake_eligible,
        result: child.result.clone(),
    }
}

fn clone_displaced(displaced: &DisplacedCompletedChild) -> DisplacedCompletedChild {
    DisplacedCompletedChild {
        completed: Box::new(clone_completed(&displaced.completed)),
    }
}

fn stash_displaced_prior(id: &str, displaced: &DisplacedCompletedChild) {
    ABORT_PRIORS.with(|priors| {
        let mut priors = priors.borrow_mut();
        // First insert wins only when it already holds produced output.
        // `or_insert` of an empty persist-cleared clone would hide the
        // start_child hydrate of `"completed output"`.
        match priors.get(id) {
            Some(existing) if !existing.completed.result.output.is_empty() => {}
            _ => {
                priors.insert(id.to_owned(), clone_displaced(displaced));
            }
        }
    });
}

fn take_stashed_prior(id: &str) -> Option<DisplacedCompletedChild> {
    ABORT_PRIORS.with(|priors| priors.borrow_mut().remove(id))
}

pub(super) fn clone_stashed_prior(id: &str) -> Option<DisplacedCompletedChild> {
    ABORT_PRIORS.with(|priors| priors.borrow().get(id).map(clone_displaced))
}

pub(super) fn stash_has_prior(id: &str) -> bool {
    // Reject `rejected_active_leftover_must_send` reads this. Abort leftover
    // still pending (abort-unacked) must not look like leftover_must_send.
    // Started `take_pending_wake_of` already cleared that mark; reject
    // leftover still reports the stash.
    if is_abort_unacked_leftover(id) {
        return false;
    }
    ABORT_PRIORS.with(|priors| priors.borrow().contains_key(id))
}

fn drop_stashed_prior(id: &str) {
    let _ = take_stashed_prior(id);
}

fn mark_aborted_wake(id: &str) {
    ABORTED_WAKES.with(|ids| {
        ids.borrow_mut().insert(id.to_owned());
    });
}

pub(super) fn is_aborted_wake(id: &str) -> bool {
    ABORTED_WAKES.with(|ids| ids.borrow().contains(id))
}

fn drop_aborted_wake(id: &str) {
    ABORTED_WAKES.with(|ids| {
        ids.borrow_mut().remove(id);
    });
    drop_abort_unacked_leftover(id);
}

fn mark_abort_unacked_leftover(id: &str) {
    ABORT_UNACKED_LEFTOVERS.with(|ids| {
        ids.borrow_mut().insert(id.to_owned());
    });
}

pub(super) fn is_abort_unacked_leftover(id: &str) -> bool {
    ABORT_UNACKED_LEFTOVERS.with(|ids| ids.borrow().contains(id))
}

fn drop_abort_unacked_leftover(id: &str) {
    ABORT_UNACKED_LEFTOVERS.with(|ids| {
        ids.borrow_mut().remove(id);
    });
}

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Query after abort is a new `handle_query`, not a waiter parked at
    /// abort time. The abort stash still has the prior when a later start
    /// took `"completed output"` out of `completed`. Persist-start fail
    /// Query can arrive before abort marks the id: live `wake_of` /
    /// `deferred_wake` is that same prior.
    pub(super) fn aborted_wake_has_restorable_prior(&self, id: &str) -> bool {
        is_aborted_wake(id)
            || is_abort_unacked_leftover(id)
            || stash_has_prior(id)
            || self
                .pending
                .get(id)
                .is_some_and(|child| child.wake_of.is_some())
            || self
                .active
                .get(id)
                .is_some_and(|child| child.deferred_wake.is_some())
    }

    /// Query after abort / persist-start fail must put Completed in
    /// `completed` before `handle_query`. Marked abort always restores.
    /// Unacked start can still hold `pending.wake_of` or `active.deferred_wake`
    /// after send already returned `NotActiveOrFinalizing` and before abort
    /// marks the id. Restore that live prior even while a continue row
    /// remains; otherwise Query parks and the 5s deadline snapshots Running.
    /// Ordinary in-flight wake with no live prior stays Running (20:35).
    pub(super) fn aborted_query_must_see_restored_prior(&self, id: &str) -> bool {
        if is_aborted_wake(id) {
            return true;
        }
        if is_abort_unacked_leftover(id) {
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
        if stash_has_prior(id) {
            return true;
        }
        // Observer Query park inserts the prior as-is, then the 5s deadline
        // sends `ready_snapshot`. A persist ref still set hides stash
        // `"completed output"`. Admit that row so Query restore overlays
        // and the waiter is not left on Running / empty. Ordinary in-flight
        // has no completed row (20:35).
        if self.completed.get(id).is_some_and(|child| {
            child.result.success
                && (child.result.output.is_empty() || child.persisted_output_ref.is_some())
        }) {
            return true;
        }
        if self.active.contains_key(id) && self.spawn_ready.has_initial_continue(id) {
            return false;
        }
        self.aborted_wake_has_restorable_prior(id)
    }

    /// Abort leftover Query after fail-closed send, before Started: the
    /// displaced Completed row still lives on `pending.wake_of`. Leftover
    /// Active/Finalizing in `active` after ordinary spawn returned does
    /// not clear that field (`start_child` does not remove `active`).
    /// Returning false on `active.contains_key` hid abort skip so Query
    /// abort else if never sent Completed `"completed output"` on
    /// `query.respond_to` while that leftover sat in `active`. Reject
    /// leftover Query is after `started_deferred` (`active` plus
    /// `uncommitted_deferred_wakes` / `rejected_deferred_must_restore`)
    /// and has no `pending.wake_of`. Ordinary Started in-flight is
    /// `active` without `pending.wake_of`. This is not generic leftover
    /// Running in `active` after `drop_live_run_id` with only
    /// `deferred_wake` / stash (abort-26 FAIL 4).
    pub(super) fn abort_pending_before_started_has_displaced_completed(&self, id: &str) -> bool {
        if self.uncommitted_deferred_wakes.contains(id) {
            return false;
        }
        self.pending.get(id).is_some_and(|child| {
            child
                .wake_of
                .as_ref()
                .is_some_and(|displaced| displaced.completed.result.success)
        })
    }

    /// Generic leftover Running in `active` after `drop_live_run_id` is the
    /// reject leftover (`deferred_wake` / `stash_has_prior`). Abort skip
    /// stays false here so reject if keeps that oneshot. Abort leftover
    /// leftover Running / Active/Finalizing in `active` after
    /// `drop_live_run_id` still has `pending.wake_of` (never taken); that
    /// is `abort_pending_before_started_has_displaced_completed`, not this
    /// helper. Do not treat `deferred_wake` or `ABORT_PRIORS` as abort skip:
    /// that was abort-26 FAIL 4.
    pub(super) fn abort_started_leftover_has_displaced_completed(&self, id: &str) -> bool {
        let _ = id;
        false
    }

    /// Abort skip for Query else if. TRUE only for abort leftover:
    /// marked abort fail-closed (`is_aborted_wake`), abort-unacked leftover
    /// (`pending.wake_of` still Some; leftover Running / Active/Finalizing
    /// in `active` after ordinary spawn returned may coexist because
    /// `start_child` does not remove `active`), abort restore overlay,
    /// `ABORT_PRIORS` while the child is not in `active`, or the
    /// pre-Started displaced Completed still on `pending` even while that
    /// leftover sits in `active`. FALSE for the reject leftover: Started
    /// `take_pending_wake_of` cleared abort-unacked, leftover Running in
    /// `active` after `drop_live_run_id` with only `deferred_wake` / stash
    /// is not abort skip (abort-26 FAIL 4). Ordinary in-flight after
    /// Started still has `live_run_ids` and stays Running (20:35).
    pub(super) fn abort_query_has_abort_specific_prior(&self, id: &str) -> bool {
        if self.rejected_deferred_must_restore(id) {
            return false;
        }
        if is_aborted_wake(id) {
            return true;
        }
        if is_abort_unacked_leftover(id) {
            return true;
        }
        if self.abort_restore_overlay_ready(id) {
            return true;
        }
        if stash_has_prior(id) {
            if self.uncommitted_deferred_wakes.contains(id) {
                return false;
            }
            // Reject leftover after Started sits in `active` with no
            // `pending.wake_of`. Abort leftover persist-start fail is still
            // pending (`abort_pending_before_started` below stays true even
            // while leftover Active/Finalizing is in `active`). Ordinary
            // in-flight after Started still has live_run_ids in active
            // (20:35). Stash-only while in `active` is not abort skip.
            if self.active.contains_key(id) {
                return false;
            }
            return true;
        }
        self.abort_started_leftover_has_displaced_completed(id)
            || self.abort_pending_before_started_has_displaced_completed(id)
    }

    fn completed_is_prior_success(&self, id: &str) -> bool {
        self.completed
            .get(id)
            .is_some_and(|child| child.result.success && !child.result.output.is_empty())
    }

    /// Push a taken displaced prior into `self.completed`. Insert first so
    /// `ready_snapshot` / `handle_query` read Completed `"completed output"`.
    /// abort-14 inserted the live `wake_of` / `deferred_wake` row as-is;
    /// ordinary finish often clears `result.output` when a persist ref is
    /// set, so Query rebuilt empty or parked Running. After insert, copy
    /// the produced output onto `completed[id].result.output` and drop a
    /// persist ref that would replace it. A taken field is pushed; this is
    /// not `restore_displaced_completion` (that path can republish a start
    /// that takes the prior back out). Answers parked query waiters still
    /// in `self.waiters`. Stash keeps a clone for a later settle after
    /// drain dropped the live child.
    fn insert_held_abort_prior_completed(
        &mut self,
        id: &str,
        mut displaced: DisplacedCompletedChild,
    ) {
        self.hydrate_completed_output_for_query(&mut displaced.completed);
        stash_displaced_prior(id, &displaced);
        // Live `wake_of` still has persist-cleared empty output. Unacked
        // start may have overwritten persist. Prefer the stash hydrated at
        // `start_child` so Query reads `"completed output"`.
        if let Some(stashed) = clone_stashed_prior(id) {
            if !stashed.completed.result.output.is_empty() {
                displaced.completed.result.output = stashed.completed.result.output;
                displaced.completed.persisted_output_ref = None;
            }
        }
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
        // Query restore reads this map. Copy produced `"completed output"`
        // onto the inserted row (stash first) and clear a persist ref that
        // would hide it. Do not re-enter `push_cloned_abort_prior` here.
        // Wire the Query event (parked waiters / Query progress) to that
        // restored snapshot. abort-18 insert-only left the waiter unsent.
        self.wire_query_event_to_restored_completed(id);
    }

    /// Stash-fallback insert when live `wake_of` / `deferred_wake` is already
    /// gone. No-op when the stash is empty: abort-13 clone-insert from stash
    /// after discarding the live take is that miss.
    fn insert_stashed_abort_prior_completed(&mut self, id: &str) {
        let Some(displaced) = clone_stashed_prior(id) else {
            return;
        };
        self.insert_held_abort_prior_completed(id, displaced);
    }

    /// `process_deadlines` already moved parked query waiters onto
    /// `ChildControl::progress`. `finish_progress` sends that Running
    /// snapshot when `active` still has the child, and does not re-read
    /// `completed`. Take those Query targets now and send the restored
    /// prior. Inspect / List futures stay.
    pub(super) fn divert_aborted_running_progress(&mut self, id: &str) {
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
                    // abort-16: both sides are `Option<SubagentSnapshot>`.
                    let snapshot = self
                        .completed
                        .get(id)
                        .map(|child| self.completed_snapshot_for_query(child))
                        .or_else(|| self.ready_snapshot(id));
                    let _ = respond_to.send(snapshot);
                }
                other => {
                    progress.target = other;
                    self.progress.push(progress);
                }
            }
        }
    }

    /// Drop leftover Running whenever an aborted displaced prior exists.
    /// A taken prior is pushed into `completed`. Do not discard that take.
    /// Deadline `active.contains_key` then cannot `queue_active_progress`
    /// `Running { turn_count: 1 }` over the restored Completed snapshot.
    /// Ordinary in-flight with no displaced prior stays Running (20:35).
    pub(super) fn force_drop_leftover_running_when_aborted_prior_exists(&mut self, id: &str) {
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
        let has_prior = live_prior
            || self.completed.contains_key(id)
            || stash_has_prior(id)
            || is_aborted_wake(id);
        if !has_prior {
            return;
        }
        if let Some(displaced) = self.drop_live_aborted_child(id) {
            self.insert_held_abort_prior_completed(id, displaced);
        }
        if !self.completed_is_prior_success(id) {
            self.insert_stashed_abort_prior_completed(id);
        }
        if self.active.contains_key(id) || self.pending.contains_key(id) {
            if let Some(displaced) = self.drop_live_aborted_child(id) {
                self.insert_held_abort_prior_completed(id, displaced);
            }
        }
    }

    /// Last-step take of live `wake_of` / `deferred_wake` into the map
    /// `handle_query` reads. Drop the live Running child so `handle_query` /
    /// `process_deadlines` cannot `queue_active_progress` a `ChildControl`
    /// snapshot. Abort-13 discarded that take and clone-inserted from the
    /// stash; empty stash left Query parked. Insert the taken value. Stash
    /// clone is only the fallback when drain already dropped the live field.
    /// Divert in-flight Query progress. Do not call
    /// `restore_displaced_completion` here: that path after insert
    /// republishes a start that takes `"completed output"` back out.
    pub(super) fn push_cloned_abort_prior(&mut self, id: &str) -> bool {
        // Hydrate live `wake_of` / `deferred_wake` and clone-stash
        // `ABORT_PRIORS` before take. `start_child` already called
        // `retain_displaced_prior_for_abort` after `pending.insert`;
        // Started clone-stashes again through `take_pending_wake_of`.
        // Query restore after unacked start may run before Started.
        self.retain_displaced_prior_for_abort(id);
        let mut displaced = self.take_displaced_wake_for_abort(id);
        if let Some(from_child) = self.drop_live_aborted_child(id) {
            if displaced.is_none() {
                displaced = Some(from_child);
            } else {
                self.insert_held_abort_prior_completed(id, from_child);
            }
        }
        if let Some(displaced) = displaced {
            self.insert_held_abort_prior_completed(id, displaced);
        } else if !self.completed_is_prior_success(id) {
            self.insert_stashed_abort_prior_completed(id);
        }
        if let Some(leftover) = self.drop_live_aborted_child(id) {
            self.insert_held_abort_prior_completed(id, leftover);
        }
        if !self.completed_is_prior_success(id) {
            self.insert_stashed_abort_prior_completed(id);
            if let Some(leftover) = self.drop_live_aborted_child(id) {
                self.insert_held_abort_prior_completed(id, leftover);
            }
        }
        self.force_drop_leftover_running_when_aborted_prior_exists(id);
        // abort-18 take-and-insert left Query waiters / Query progress on
        // persist-hidden empty or leftover Running. Overlay stash
        // `"completed output"`, then send that snapshot on the Query event.
        self.wire_query_event_to_restored_completed(id);
        self.completed_is_prior_success(id)
    }

    /// Parked continues must not go through `restore_displaced_completion`
    /// into a new `wake_completed_child`. That take removes the prior
    /// Completed row and leaves `Running { turn_count: 1 }` for query.
    fn suppress_aborted_start_republication(&mut self, id: &str, admit_continue: bool) {
        let _ = self.reject_pending_wakes_for_id(id);
        if self.draining_wake_id.as_deref() == Some(id) {
            self.draining_wake_id = None;
        }
        if !admit_continue && !self.skipped_metadata_wake_ids.contains(id) {
            self.spawn_ready.reject_terminal(id);
        }
    }

    /// Drop the aborted start from both live maps. `start_child` can insert
    /// `pending` without removing `active`. A taken field is stashed so the
    /// caller can push it; take-and-drop is the miss.
    fn drop_live_aborted_child(&mut self, id: &str) -> Option<DisplacedCompletedChild> {
        let mut displaced = None;
        if let Some(mut child) = self.active.remove(id) {
            child.cancellation.cancel();
            child.control.cancel();
            if let Some(from_child) = child.deferred_wake.take() {
                stash_displaced_prior(id, &from_child);
                displaced = Some(from_child);
            }
            drop(child);
        }
        if let Some(mut child) = self.pending.remove(id) {
            child.cancellation.cancel();
            if let Some(from_child) = child.wake_of.take() {
                stash_displaced_prior(id, &from_child);
                if displaced.is_none() {
                    displaced = Some(from_child);
                } else {
                    self.insert_held_abort_prior_completed(id, from_child);
                }
            }
            drop(child);
        }
        self.turn_end_held.remove(id);
        self.terminal_outputs.remove(id);
        displaced
    }

    /// Reject parked continues, take the live prior, drop both live maps,
    /// insert that taken value into `completed`. Restore while the new child
    /// is still live republishes a start that takes `"completed output"` back
    /// out. Drop-both then `restore_displaced_completion` is not enough.
    /// Abort-13 clone-stash then clone-insert after discarding the take is
    /// not enough. Last step is take-and-insert, divert in-flight Query
    /// progress, answer waiters. No `restore_displaced_completion` after
    /// that insert.
    fn abort_restore_prior(&mut self, id: &str, admit_continue: bool) -> bool {
        self.suppress_aborted_start_republication(id, admit_continue);
        self.retain_displaced_prior_for_abort(id);
        let mut displaced = self.take_displaced_wake_for_abort(id);
        if let Some(from_child) = self.drop_live_aborted_child(id) {
            if displaced.is_none() {
                displaced = Some(from_child);
            } else {
                self.insert_held_abort_prior_completed(id, from_child);
            }
        }
        if let Some(displaced) = displaced {
            self.insert_held_abort_prior_completed(id, displaced);
        }
        self.push_completed_output_onto_query_restore(id)
    }

    /// `Started` keeps the displaced Completed snapshot on the promoted child.
    /// Abort restore reads `ActiveChild.deferred_wake`, then the clone stashed
    /// here so drain-settle cannot drop the only copy. Ordinary `started()`
    /// success is not inserted into `uncommitted_deferred_wakes`, so that run
    /// still `begin_terminalization`. The Started handler pushes this return
    /// onto `ActiveChild.deferred_wake`. Query restore takes that live field
    /// and inserts it; it does not clone-insert from this stash as the only
    /// copy.
    pub(super) fn take_pending_wake_of(
        pending: &mut PendingChild,
    ) -> Option<DisplacedCompletedChild> {
        // Started: this is no longer the persist-start-fail pending leftover.
        // Reject leftover after `started_deferred` must report `stash_has_prior`
        // so leftover_must_send stays true; abort-unacked would hide that.
        drop_abort_unacked_leftover(&pending.request.id);
        let displaced = pending.wake_of.take();
        if let Some(ref snapshot) = displaced {
            // Clone-stash after `pending.insert` already hydrated the live
            // field. Started takes that hydrated prior so abort / Query
            // restore still insert `"completed output"` if drain drops
            // `deferred_wake`.
            stash_displaced_prior(&pending.request.id, snapshot);
        }
        displaced
    }

    /// Clone live `deferred_wake` / `wake_of` into `ABORT_PRIORS` without
    /// `Option::take`, and write produced output onto the live field.
    /// `start_child` calls this after `pending.insert`. Abort-13 took
    /// through `take_pending_wake_of` and pushed back; Query restore then
    /// clone-inserted from that stash and still missed Completed
    /// `"completed output"`. Drain later settling the new run must not be
    /// the only copy: stash is the fallback after that drop. Query restore
    /// takes the live field and inserts it. Live write-back is required:
    /// a persist-cleared empty `wake_of` plus a later empty persist load
    /// would take-and-insert empty and park Query on leftover Running.
    pub(super) fn retain_displaced_prior_for_abort(&mut self, id: &str) {
        let hydrated = if let Some(displaced) = self
            .active
            .get(id)
            .and_then(|child| child.deferred_wake.as_ref())
        {
            let mut cloned = clone_displaced(displaced);
            self.hydrate_completed_output_for_query(&mut cloned.completed);
            Some(cloned)
        } else if let Some(displaced) = self
            .pending
            .get(id)
            .and_then(|child| child.wake_of.as_ref())
        {
            let mut cloned = clone_displaced(displaced);
            self.hydrate_completed_output_for_query(&mut cloned.completed);
            Some(cloned)
        } else {
            None
        };
        let Some(hydrated) = hydrated else {
            return;
        };
        stash_displaced_prior(id, &hydrated);
        // Abort leftover: `pending.wake_of` is still Some (Started has not
        // taken it). `start_child` can insert pending without removing
        // leftover Running in `active`; `drop_live_run_id` can then leave
        // that row. Still mark abort-unacked so skip stays true for that
        // abort leftover. Reject leftover after `started_deferred` has no
        // `pending.wake_of` and must not re-take the mark.
        if self
            .pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some())
            && !self.uncommitted_deferred_wakes.contains(id)
        {
            mark_abort_unacked_leftover(id);
        }
        if hydrated.completed.result.output.is_empty() {
            return;
        }
        let output = hydrated.completed.result.output.clone();
        if let Some(displaced) = self
            .active
            .get_mut(id)
            .and_then(|child| child.deferred_wake.as_mut())
        {
            displaced.completed.result.output = output;
            displaced.completed.persisted_output_ref = None;
            return;
        }
        if let Some(displaced) = self
            .pending
            .get_mut(id)
            .and_then(|child| child.wake_of.as_mut())
        {
            displaced.completed.result.output = output;
            displaced.completed.persisted_output_ref = None;
        }
    }

    /// `Option::take` of pending `wake_of`, then active `deferred_wake`.
    /// Caller must insert the taken value into `completed` (or drop-live
    /// will take whatever is left). Stash a clone so drain-settle still has
    /// a fallback. Do not push the field back: abort-13 push-back plus
    /// clone-insert from stash discarded the live take. Do not return a
    /// stash clone: `restore_displaced_wake_run` would then call
    /// `restore_displaced_completion` after abort already inserted.
    pub(super) fn take_displaced_wake_for_abort(
        &mut self,
        id: &str,
    ) -> Option<DisplacedCompletedChild> {
        if let Some(child) = self.pending.get_mut(id)
            && let Some(displaced) = child.wake_of.take()
        {
            stash_displaced_prior(id, &displaced);
            return Some(displaced);
        }
        if let Some(child) = self.active.get_mut(id)
            && let Some(displaced) = child.deferred_wake.take()
        {
            stash_displaced_prior(id, &displaced);
            return Some(displaced);
        }
        None
    }

    /// Commit or abort a wake whose `Started` deferred admission.
    /// Unique abort name: `wake_reject.rs` already owns
    /// `handle_settle_deferred_start`. `is_committed: false` restores the
    /// prior Completed snapshot even if drain stashed or later settled the
    /// new run, and does not put the child back in `active`. That would stay
    /// `Running { turn_count: 1 }`. Ordinary Ok still goes through
    /// `begin_terminalization` (20:35). This path is abort / rejected
    /// deferred only. It does not send every completed run through restore
    /// (19:54 hang).
    pub(super) fn handle_abort_settle_deferred_start(
        &mut self,
        subagent_id: String,
        is_committed: bool,
        respond_to: oneshot::Sender<bool>,
    ) {
        if is_aborted_wake(&subagent_id) {
            // Prior should already be back. A later setup-failure settle may
            // have published Failed over it, or restore may have republished
            // a Running child; drop both live maps then push the stash clone.
            // A Failed row is not restored.
            self.drop_stashed_drain_runs_for(&subagent_id);
            let restored = self.abort_restore_prior(&subagent_id, false);
            let _ = respond_to.send(restored);
            return;
        }
        if is_committed {
            drop_stashed_prior(&subagent_id);
            drop_aborted_wake(&subagent_id);
            let Some(mut child) = self.active.remove(&subagent_id) else {
                let _ = respond_to.send(false);
                return;
            };
            let Some(displaced) = child.deferred_wake.take() else {
                self.active.insert(subagent_id, child);
                let _ = respond_to.send(false);
                return;
            };
            self.uncommitted_deferred_wakes.remove(&subagent_id);
            self.activate_wake_incarnation(&subagent_id);
            self.active.insert(subagent_id.clone(), child);
            self.admit_spawn_ready_messages(&subagent_id);
            // Commit keeps the new run. The prior record is not the
            // live snapshot anymore.
            drop(displaced);
            let _ = respond_to.send(true);
            return;
        }
        self.retain_displaced_prior_for_abort(&subagent_id);
        mark_aborted_wake(&subagent_id);
        self.drop_stashed_drain_runs_for(&subagent_id);
        let admit_continue = self
            .pending
            .get(&subagent_id)
            .map(|child| child.admit_continue_on_finish)
            .or_else(|| {
                self.active
                    .get(&subagent_id)
                    .map(|child| child.admit_continue_on_finish)
            })
            .unwrap_or(false);
        self.uncommitted_deferred_wakes.remove(&subagent_id);
        // Reject parked continues and drop both live maps before clone-insert.
        // Pushing the clone while the new child is still live republishes a
        // start that takes the prior Completed row back out of `completed`.
        // A taken field is stashed then clone-inserted. Leave the stash: a
        // later setup-failure settle can still push over Failed.
        let restored = self.abort_restore_prior(&subagent_id, admit_continue);
        if restored {
            self.running_count_changed();
            self.note_failed_wake_teardown_hold(&subagent_id);
        }
        // Skipped metadata still admits the parked continue.
        // A rejected deferred start leaves the flag unset and rejects.
        // Call reject_terminal directly so a one-pass drain cannot
        // skip this reject.
        if admit_continue {
            self.admit_spawn_ready_messages(&subagent_id);
        } else {
            self.spawn_ready.reject_terminal(&subagent_id);
        }
        let _ = respond_to.send(restored);
    }

    /// Whether `finish_child` must restore the displaced snapshot instead of
    /// publishing the new run. Abort / rejected deferred / uncommitted settle
    /// still hold the prior completion on the live child. A skipped-metadata
    /// wake that was admitted, and an ordinary completed-child wake committed
    /// at start, keep the new run. The displaced snapshot still survives
    /// Started so a failed committed-at-start abort can restore later, not at
    /// drain.
    pub(super) fn wake_finish_must_restore_displaced(
        &self,
        record: &ChildRecord<R::Control>,
        id: &str,
        success: bool,
    ) -> bool {
        match record {
            ChildRecord::Pending(child) => {
                !child.admit_continue_on_finish
                    && (child.wake_of.is_some()
                        || (!success && (is_aborted_wake(id) || stash_has_prior(id))))
            }
            ChildRecord::Active(child) => {
                !child.admit_continue_on_finish
                    && (child.deferred_wake.is_some()
                        && (self.uncommitted_deferred_wakes.contains(id) || !success)
                        || (!success && (is_aborted_wake(id) || stash_has_prior(id))))
            }
        }
    }

    /// Restore a displaced snapshot taken from the finishing record. Caller
    /// uses `take_failed_pre_start_wake` (`Option::take`) so a successful
    /// committed-at-start wake does not drop a snapshot abort still needs
    /// unless `wake_finish_must_restore_displaced` is true. Abort restore
    /// itself is `handle_abort_settle_deferred_start` with `is_committed: false`.
    pub(super) fn restore_taken_wake_snapshot(
        &mut self,
        id: &str,
        mut displaced: DisplacedCompletedChild,
        explicitly_killed: bool,
        disposition: PendingDisposition,
        error: Option<&String>,
    ) {
        tracing::warn!(
            subagent_id = %id,
            error = ?error,
            "subagent wake failed before start; keeping prior record",
        );
        displaced.completed.wake_eligible &=
            !explicitly_killed && disposition != PendingDisposition::Cancelled;
        let parent_session_id = displaced.completed.request.parent_session_id.clone();
        mark_aborted_wake(id);
        self.uncommitted_deferred_wakes.remove(id);
        self.drop_stashed_drain_runs_for(id);
        self.turn_end_held.remove(id);
        self.terminal_outputs.remove(id);
        self.insert_held_abort_prior_completed(id, displaced);
        let _ = self.push_cloned_abort_prior(id);
        self.running_count_changed();
        self.hold_failed_wake_teardown.remove(id);
        self.resolve_teardown_drain_waiters(&parent_session_id);
        self.start_queued_within_capacity();
    }
}
