//! Pre-start wake rollback: prior Completed back, activation disposition kept.
//!
//! Drain leaves `draining_wake_id` set so a one-pass drain cannot
//! `reject_spawn_ready_ids` the parked continue (that helper skips while
//! the guard matches and `has_initial_continue`). `restore_displaced_completion`
//! does not take `spawn_ready` at restore start. After insert (and on the
//! age-floor return) it answers `pending_wakes` ineligible, then delivers
//! this id's parked `begin()` continue only when the id is not still live.
//! A take while `pending` or `active` still holds the child fills the named
//! `begin()` oneshot before `try_recv` (rollback-8 `"killed"` at
//! `agent_targets_tests.rs:331`) and steals skip-admit continues
//! (rollback-7 refill hang). Finish-child of a failed pre-start wake goes
//! through `restore_taken_wake_snapshot` (`wake_abort.rs`) without this
//! restore; that path calls `answer_failed_pre_start_wake_continue` at the
//! existing finish-child site and also does not take `spawn_ready` at
//! restore start. Do not `handle_resolved_send` a Wake: that
//! `completed.remove` + `start_child` replaces the activation child with a
//! killed/new run. Ordinary Ok completed runs still `begin_terminalization`
//! (20:35). This module does not send those runs through restore (19:54 hang).
//! Failed-wake hold stays the 18:00 three-set.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{
    ChildRunner, DisplacedCompletedChild, MAX_COMPLETED_ENTRIES,
};

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Push the displaced Completed snapshot back and keep its activation
    /// disposition (`wake_eligible` already applied by the caller). A taken
    /// field is inserted into `completed`. Query waiters get that snapshot.
    /// `pending_wakes` are answered ineligible after insert, not started as
    /// a new wake. Do not take `spawn_ready` at restore start: that take
    /// never re-parks (rollback-4). Do not `handle_resolved_send` a Wake
    /// after insert: that `completed.remove` + `start_child` steals the
    /// activation child. Unconditional after-insert `spawn_ready.take` of
    /// every restore answers the continue as killed and steals skip-admit
    /// continues (rollback-7 refill hang, rollback-8 `"killed"` at
    /// `agent_targets_tests.rs:331`). After insert, deliver this id's
    /// parked `begin()` continue only when the id is not still live, so
    /// `response_outcome` at `active_message_tests.rs:370` observes
    /// `NotActiveOrFinalizing` without stretching `TEST_WAIT`. After
    /// answering parks, write `wake_eligible` back so an ineligible resolve
    /// cannot leave the restored killed row looking like setup_failure
    /// (retry parks) or the setup_failure row looking like killed
    /// (`agent_targets_tests.rs:375`).
    pub(super) fn restore_displaced_completion(&mut self, displaced: DisplacedCompletedChild) {
        let id = displaced.completed.request.id.clone();
        let age = displaced.completed.completion_age;
        let wake_eligible = displaced.completed.wake_eligible;
        let retained_age_floor = self
            .next_completion_age
            .saturating_sub(MAX_COMPLETED_ENTRIES as u64);
        if age < retained_age_floor {
            self.graph.remove(&id);
            self.clear_target_incarnation(&id);
            for waiter in self.waiters.remove(&id).unwrap_or_default() {
                let _ = waiter.respond_to.send(None);
            }
            self.answer_rollback_parked_continues(&id);
            return;
        }
        self.restore_completed_incarnation(&id);
        let snapshot = self.completed_snapshot_for_query(&displaced.completed);
        for waiter in self.waiters.remove(&id).unwrap_or_default() {
            let _ = waiter.respond_to.send(Some(snapshot.clone()));
        }
        let index = self
            .completed_order
            .iter()
            .position(|entry| {
                self.completed
                    .get(entry)
                    .is_some_and(|completed| completed.completion_age > age)
            })
            .unwrap_or(self.completed_order.len());
        self.completed.insert(id.clone(), *displaced.completed);
        self.completed_order.insert(index, id.clone());
        // begin() of a published wake parks the granted continue in
        // spawn_ready (`respond_to: Some`). Drain may leave draining_wake_id
        // set so reject_spawn_ready_ids skips. Do not take spawn_ready at
        // restore start. After insert, answer ineligible pending_wakes, then
        // deliver this id's begin() continue only when the id is not still
        // live (pending/active still holding the child is rollback-8
        // `"killed"` at 331 and rollback-7 skip-admit). Restore of a
        // finished wake has already dropped those maps, so the parked
        // oneshot is NotActiveOrFinalizing for response_outcome.
        self.answer_rollback_parked_continues(&id);
        if let Some(child) = self.completed.get_mut(&id) {
            child.wake_eligible = wake_eligible;
        }
    }
}
