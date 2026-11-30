//! Completed-child wake at the session concurrent limit stays queued until
//! a slot frees, then that parked continue is Accepted.
//!
//! `wake_completed_child` Enqueue parks the continue in `spawn_ready` and
//! the spawn in `queued`. Send-path skip-15 Start-admission
//! (`admit_continue_oneshot_after_send` →
//! `admit_start_admission_continue_on_live_oneshot`) would
//! `acknowledge_initial` Accepted while the slot is still full, so
//! `!wake.is_finished()` fails. Skip that admit until a slot frees.
//!
//! After `start_queued_within_capacity` `start_child`s, the id is pending
//! with `wake_of` and the parked continue. skip-21
//! `observers_pre_start_continue_must_not_accept` plus actor-poll
//! `release_pre_start_observer_continue_on_actor_poll` treat that
//! `TestCompletionData` shape as observers pre-start and reply
//! `NotActiveOrFinalizing` before `Started` can
//! `admit_spawn_ready_messages`. Do not invert observers: only ids that
//! were queued as wakes are admitted here. Ordinary Start (sibling
//! same-id next-turn) is not queued and still admits after
//! `handle_send_active_message`. Ordinary Ok still `begin_terminalization`
//! (20:35). Failed-wake hold stays the 18:00 three-set. This module does
//! not send every completed run through restore (19:54 hang). This module
//! does not take a field it does not push. Do not restore skip-8/9/13.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// True while this id is parked at the session concurrent limit and has
    /// not started. The continue oneshot must stay open.
    fn wake_is_queued_at_concurrent_limit(&self, subagent_id: &str) -> bool {
        self.queued.contains_id(subagent_id)
    }

    /// After `handle_send_active_message`, admit the parked continue unless
    /// this id is still queued at the concurrent limit. A queued wake must
    /// keep the oneshot open (`!wake.is_finished()`) until dequeue
    /// `start_child` and this module admits that continue. Ordinary Start
    /// still goes through `admit_continue_unless_unpublished`.
    pub(super) fn admit_continue_unless_queued_at_concurrent_limit(&mut self, subagent_id: &str) {
        if self.wake_is_queued_at_concurrent_limit(subagent_id) {
            return;
        }
        self.admit_continue_unless_unpublished(subagent_id);
    }

    /// Slot-free path: start queued spawns, then `acknowledge_initial`
    /// Accepted on a concurrent-limit wake continue before actor-poll
    /// observer `NotActiveOrFinalizing`. Observers pre-start never entered
    /// `queued`, so they stay for `release_pre_start_observer_continue_on_actor_poll`.
    pub(super) fn start_queued_and_admit_concurrent_limit_continues(&mut self) {
        let queued_wake_ids: Vec<String> = self
            .queued
            .iter()
            .filter(|queued| queued.wake_origin.is_some() || queued.wake.is_some())
            .map(|queued| queued.request.id.clone())
            .collect();
        self.start_queued_within_capacity();
        for id in queued_wake_ids {
            if self.wake_is_queued_at_concurrent_limit(&id) {
                continue;
            }
            if !self.pending.contains_key(&id) && !self.active.contains_key(&id) {
                continue;
            }
            if !self.spawn_ready.has_initial_continue(&id) {
                continue;
            }
            self.admit_spawn_ready_messages(&id);
        }
    }
}
