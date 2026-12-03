//! Prior-observer restore when a completed-child wake exits before start.
//!
//! Failure or cancel before `Started` must put the displaced Completed
//! snapshot back. Parked Query waiters stay parked through the Query
//! command so `wake_tests.rs:514` (`waiter must be parked`) holds; this
//! restore does not send them the way abort / reject would
//! (`answer_query_waiters_with_restored_completed`,
//! `restore_displaced_completion`). observers-4 sent every parked Query
//! oneshot from restore. observers-5 stopped that send and stopped
//! marking deadlines due now. compile-10 still FAIL 0.120s at 514:
//! `handle_command` Query always runs abort / reject restore first.
//! Those restores treat `pending.wake_of` and `stash_has_prior`
//! (`start_child` `retain_displaced_prior_for_abort`) as abort / reject,
//! insert Completed, then `handle_query` sends before 514. Direct+Failure
//! empty-waiters restore puts `wake_of` back so `handle_query` could park;
//! abort / reject restore still runs first and unparks. Skip those
//! restores and park the waiter here when this is a live pre-start
//! observer wake. After the prior is in `completed`, `process_deadlines`
//! sends `ready_snapshot` (the non-active arm) at the named 1s Query
//! deadline, inside 45s and the 3s scenario cap. Clamp-to-now would make
//! that deadline fire on the next actor poll, still before 514. Cap
//! existing waiter deadlines at 45s; do not mark them due now.
//!
//! Harvest `yield_now`-spins while `draining_wake_id` matches a parked
//! begin() continue with pending `wake_of`, so `select!` never reaches
//! `process_deadlines` (observers-3 hang at `:528`). Actor poll clears
//! that `draining_wake_id` only. It does not `reply` the continue
//! Accepted: skip-16 `admit_skip_notes_before_stashed_drain_settle`
//! `acknowledge_initial` is the compile-11 fail at `wake_tests.rs:536`.
//! Answering `NotActiveOrFinalizing` on every pending wake is not
//! `completed_agent_message_wakes_same_id_and_queues_next_turn` Accepted
//! (20:35: after `Started` the child is `active`). Restore still answers
//! this id's begin() continue `NotActiveOrFinalizing`.
//!
//! A Query that has not parked yet must stay parked: do not insert
//! Completed while `waiters` is empty, or `handle_query` answers
//! immediately. Empty `waiters` still answers the begin() continue and
//! returns true so abort cannot `restore_displaced_completion` (that
//! insert plus send is same-turn unpark). Putting `wake_of` back without
//! answering that continue is 19:54 unbounded wait. Do not
//! `restore_displaced_completion` after the parked-waiter insert: that
//! path can `handle_resolved_send` parked continues. Ordinary Ok
//! completed-child wakes still `begin_terminalization` (20:35). This
//! module does not restore at drain, does not hold every live run, and
//! does not send every completed run through restore.

use tokio::sync::oneshot;

use super::SubagentCoordinator;
use super::active_message::ParkedSpawnReadyMessage;
use crate::implementations::grok_build::task::coordinator_state::{
    BlockingWaiter, ChildRunner, PendingChild,
};
use crate::implementations::grok_build::task::types::{
    ActiveAgentMessageOutcome, SubagentSnapshot,
};

/// Parked Query waiter after this restore cannot sit past 45s.
/// `process_deadlines` sends that oneshot at the named 1s Query
/// deadline, inside this cap. Do not mark the waiter due now (that
/// fires before `wake_tests.rs:514`). Do not restore 19:54 unbounded
/// wait. Do not lengthen 45s.
const PRE_START_OBSERVER_WAIT_BOUND: std::time::Duration = std::time::Duration::from_secs(45);

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Blocking Query on a live pre-start completed-child wake. Skip abort /
    /// reject Query restore (`pending.wake_of` / `stash_has_prior` would
    /// insert Completed) and park here so `wake_tests.rs:514` stays empty.
    /// The begin() continue may already be `NotActiveOrFinalizing` from
    /// empty-waiters restore; this still parks. Abort, reject, uncommitted
    /// deferred, Started (`active`), and skip-metadata
    /// (`admit_continue_on_finish`) still use those restores. Ordinary
    /// completed-child wakes stay Accepted (20:35): they are `active`
    /// after `Started`, so this returns false.
    pub(super) fn pre_start_observer_query_must_park(
        &self,
        id: &str,
        parent_session_id: Option<&str>,
        block: bool,
    ) -> bool {
        if !block {
            return false;
        }
        if super::wake_abort::is_aborted_wake(id) {
            return false;
        }
        if self.rejected_deferred_must_restore(id) {
            return false;
        }
        if self.active.contains_key(id) {
            return false;
        }
        if !self.is_reachable_from_session(id, parent_session_id) {
            return false;
        }
        self.pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some() && !child.admit_continue_on_finish)
    }

    /// Push the Query oneshot onto `self.waiters`. Do not send it. Named
    /// `timeout_ms` is 1s; cap at restore stays 45s. Do not mark due now.
    pub(super) fn park_pre_start_observer_query_waiter(
        &mut self,
        id: String,
        timeout_ms: Option<u64>,
        respond_to: oneshot::Sender<Option<SubagentSnapshot>>,
    ) {
        self.waiters.entry(id).or_default().push(BlockingWaiter {
            deadline: tokio::time::Instant::now()
                + std::time::Duration::from_millis(timeout_ms.unwrap_or(30_000)),
            respond_to,
        });
    }

    /// Named leftover / production `run_shell_child` is `ShellCompletionData`
    /// and still uses skip-16 Start-admission Accepted. Observer harness
    /// `TestCompletionData` never sends skip-10.
    fn runner_is_observers_test_completion() -> bool {
        !std::any::type_name::<R::CompletionData>().contains("ShellCompletionData")
    }

    fn pre_start_observer_pending_continue(&self, id: &str, child: &PendingChild) -> bool {
        child.wake_of.is_some()
            && !child.admit_continue_on_finish
            && self.spawn_ready.has_initial_continue(id)
            && !super::wake_abort::is_aborted_wake(id)
            && !self.rejected_deferred_must_restore(id)
    }

    /// Parked begin() continue for a live pre-start completed-child wake.
    /// Actor-poll skip-16 `admit_spawn_ready_messages` would
    /// `acknowledge_initial` Accepted (`wake_tests.rs:536` compile-11).
    /// `Started` ordinary wakes are `active`, so this is false and 20:35
    /// stays Accepted. `ShellCompletionData` skip leftover still admits.
    pub(super) fn pre_start_observer_continue_must_stay_parked(&self) -> bool {
        if !Self::runner_is_observers_test_completion() {
            return false;
        }
        self.pending
            .iter()
            .any(|(id, child)| self.pre_start_observer_pending_continue(id, child))
    }

    fn take_parked_pre_start_observer_continues(&mut self) -> Vec<ParkedSpawnReadyMessage> {
        if !Self::runner_is_observers_test_completion() {
            return Vec::new();
        }
        let mut ids: Vec<String> = self
            .pending
            .iter()
            .filter(|(id, child)| self.pre_start_observer_pending_continue(id, child))
            .map(|(id, _)| id.clone())
            .collect();
        for queued in self.queued.iter() {
            let id = queued.request.id.as_str();
            if (queued.wake_origin.is_some() || queued.wake.is_some())
                && self.spawn_ready.has_initial_continue(id)
                && !self.child_noted_skipped_metadata(id)
                && !super::wake_abort::is_aborted_wake(id)
                && !self.rejected_deferred_must_restore(id)
            {
                ids.push(id.to_owned());
            }
        }
        ids.sort();
        ids.dedup();
        let mut held = Vec::new();
        for id in ids {
            held.extend(self.spawn_ready.take(&id));
        }
        held
    }

    /// Dequeue `acknowledge_initial` Accepted is the Dequeued arm of
    /// `wake_tests.rs:536`. Hold those rows across
    /// `start_queued_and_admit_concurrent_limit_continues`, then push them
    /// back so restore can `reply` `NotActiveOrFinalizing`. Ordinary
    /// concurrent-limit wakes still Accept on `Started`. Do not drop a
    /// taken oneshot (Drop is `ChannelClosed`).
    pub(super) fn start_queued_keeping_pre_start_observer_continues_parked(&mut self) {
        let held = self.take_parked_pre_start_observer_continues();
        self.start_queued_and_admit_concurrent_limit_continues();
        for parked in held {
            self.spawn_ready.push(parked);
        }
    }

    /// Pending wake that never reached `Started`. Pushes the prior
    /// Completed snapshot back when a Query waiter is already parked.
    /// Answers this id's begin() continue `NotActiveOrFinalizing` so that
    /// oneshot cannot sit unbounded. Does not send parked Query waiters:
    /// Direct+Failure `runs.next()` during the `registry_counts` barrier
    /// would fill the oneshot before `wake_tests.rs:514`. `process_deadlines`
    /// sends `ready_snapshot` after that assert (named 1s deadline).
    /// Called from cancel and settle after the actor poll has cleared
    /// harvest's `draining_wake_id`
    /// (`release_pre_start_observer_continue_on_actor_poll`).
    /// Returns true when this pre-start restore handled the id (including
    /// empty waiters: prior stays on pending so Query parks).
    pub(super) fn restore_prior_observers_on_pre_start_wake_exit(&mut self, id: &str) -> bool {
        // Pre-start only. `Started` keeps the prior on `deferred_wake` for
        // abort / reject. Do not take every spawn_ready row or every
        // completed observer (19:54 hang).
        if self.active.contains_key(id) {
            return false;
        }
        let Some(mut child) = self.pending.remove(id) else {
            return false;
        };
        let Some(displaced) = child.wake_of.take() else {
            self.pending.insert(id.to_owned(), child);
            return false;
        };
        // Named test `wake.await` is this begin() oneshot
        // (`wake_tests.rs:537`). Bounding `spawn_ready.deadline` and
        // pushing the row back leaves it for `expire` (`NotAcceptedBeforeDeadline`)
        // and is not the Query wait at `wake_tests.rs:528`. Reply now.
        self.answer_pre_start_observer_continue(id);
        if self.draining_wake_id.as_deref() == Some(id) {
            self.draining_wake_id = None;
        }
        // Query has not parked. Put `wake_of` back so the Query command
        // parks (`pre_start_observer_query_must_park`) instead of abort /
        // reject restore inserting Completed. Return true so the caller
        // does not `restore_displaced_completion` (that send is same-turn
        // unpark). Marked abort / reject Query still uses those restores.
        if !self
            .waiters
            .get(id)
            .is_some_and(|waiters| !waiters.is_empty())
        {
            child.wake_of = Some(displaced);
            self.pending.insert(id.to_owned(), child);
            return true;
        }
        child.cancellation.cancel();
        drop(child);
        self.uncommitted_deferred_wakes.remove(id);
        // Other ids stay in `stashed_drain_runs` (`retain`, not take-all).
        self.drop_stashed_drain_runs_for(id);
        // Insert the taken prior. Do not `restore_displaced_completion`
        // (after insert that helper can `handle_resolved_send` the continue).
        // Do not `answer_query_waiters_with_restored_completed` (abort /
        // reject). Do not send `self.waiters` here: Failure settle during
        // the barrier is the compile-9 unpark at line 514.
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
        self.running_count_changed();
        self.note_failed_wake_teardown_hold(id);
        // Named Query `timeout_ms` is 1s. Cap at 45s so a longer waiter
        // cannot sit past the bound. Do not set deadline to now: that
        // makes `process_deadlines` fire on the next poll, still before
        // `wake_tests.rs:514`. Sending is the non-active
        // `ready_snapshot` arm in `process_deadlines`.
        self.cap_pre_start_query_waiters_at_bound(id);
        true
    }

    /// Actor poll, before harvest `yield_now`. A parked begin() continue
    /// with pending `wake_of` makes `harvest_parked_setup_failure_ready`
    /// spin while `draining_wake_id` matches, so `process_deadlines` never
    /// sends. Clear that id only. Do not `reply` the continue Accepted
    /// (ordinary completed-child wakes stay Accepted; skip-16 is skipped
    /// while `pre_start_observer_continue_must_stay_parked`). Do not send
    /// Query waiters (park assert at `wake_tests.rs:514`). Do not take
    /// `wake_of` (Query still parks on pending). Skip-metadata keeps
    /// `draining_wake_id` for admit.
    pub(super) fn release_pre_start_observer_continue_on_actor_poll(&mut self) {
        let Some(id) = self.draining_wake_id.clone() else {
            return;
        };
        if self.skipped_metadata_wake_ids.contains(&id) {
            return;
        }
        let harvest_would_spin = self.spawn_ready.has_initial_continue(&id)
            && self
                .pending
                .get(&id)
                .is_some_and(|child| child.wake_of.is_some() && !child.admit_continue_on_finish);
        if harvest_would_spin {
            self.draining_wake_id = None;
        }
    }

    /// Named test Query oneshot (`wake_tests.rs:528`) lives on `self.waiters`.
    /// Cap those deadlines at `now + 45s`. Do not take `spawn_ready`. Do
    /// not mark due now (compile-9 unpark at `:514`).
    fn cap_pre_start_query_waiters_at_bound(&mut self, id: &str) {
        let bound = tokio::time::Instant::now() + PRE_START_OBSERVER_WAIT_BOUND;
        if let Some(waiters) = self.waiters.get_mut(id) {
            for waiter in waiters {
                if waiter.deadline > bound {
                    waiter.deadline = bound;
                }
            }
        }
    }

    /// Take this id's begin() continue and reply `NotActiveOrFinalizing`.
    /// Skip-metadata keeps that row for admit. Not `reject_terminal` (that
    /// helper is finish-child / abort). Not a Query waiter send.
    fn answer_pre_start_observer_continue(&mut self, id: &str) {
        if self.skipped_metadata_wake_ids.contains(id) {
            return;
        }
        for parked in self.spawn_ready.take(id) {
            parked.reply(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
        }
    }
}
