//! Failed-wake teardown hold: refuse sends until the runner future returns.
//!
//! The 18:00 hold is three-set: `hold_failed_wake_teardown` AND `completed`
//! AND `live_run_ids`. Ordinary completed-child wakes never enter the hold
//! set. 19:54 restore-every-completed is not restored here (that hang sent
//! every completed run through restore). 20:35 ordinary Ok still
//! `begin_terminalization` in the actor poll path.

#[path = "wake_failed_teardown_release.rs"]
mod wake_failed_teardown_release;

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Drop the live runner id after `runs` yields. Clearing the hold here
    /// is the runner-return release so a later send can wake.
    /// A cancelled retry (`drop_rejected_stashed_drain_runs` restored
    /// `completed` without noting hold) stays in occupancy until
    /// `RegistryCounts` samples it. Keep refuse stays the 18:00 three-set.
    pub(super) fn drop_live_run_id(&mut self, id: &str) {
        self.maybe_note_cancelled_retry_occupancy(id);
        self.live_run_ids.remove(id);
        self.hold_failed_wake_teardown.remove(id);
        // Runner-return: settle `is_committed: false` leaves this id in
        // `uncommitted_deferred_wakes`. Clear it so the later
        // `"after teardown"` ordinary Started admit stays Accepted.
        // Skip-15 still parks until settle while the runner is live.
        // Do not gate that admit on `rejected_deferred_must_restore`.
        self.uncommitted_deferred_wakes.remove(id);
    }

    /// Prior completion is back while this runner is still in `live_run_ids`.
    /// Ordinary completed-child wakes are not inserted: they `drop_live_run_id`
    /// before `begin_terminalization` puts a new row in `completed`.
    pub(super) fn note_failed_wake_teardown_hold(&mut self, id: &str) {
        if self.live_run_ids.contains(id) {
            self.hold_failed_wake_teardown.insert(id.to_owned());
        }
    }

    /// Runner already yielded: `drop_live_run_id` ran. Do not treat a
    /// drain-stashed Ready row as gone while `live_run_ids` still has the
    /// id: that stash is the held parked-continue harvest, not
    /// runner-return, and dropping the hold lets a too-early send Wake and
    /// park. Do not consult `runs.iter()`: unlink during poll makes that
    /// walk miss a future still waiting on `finish`.
    fn release_failed_wake_holds_for_gone_runners(&mut self) {
        // Keep while `live_run_ids` still has the id.
        self.hold_failed_wake_teardown
            .retain(|id| self.live_run_ids.contains(id));
    }

    /// Prior completion is back and the failed-wake runner has not returned.
    /// Ordinary completed-child wakes are not held: they never have both
    /// `completed` and `live_run_ids` (drop runs before terminalize).
    pub(super) fn failed_wake_runner_still_tearing_down(&mut self, id: &str) -> bool {
        // Teardown-10 re-noted only when pending/active were already empty.
        // That window is the `resolve_inactive_child_id` keep-true call
        // (`active_message.rs:932`) after `spawning_child` Park and after
        // `resolve_owned_child_id` Admit (`active_message.rs:738`). The
        // too-early send never reaches those lines: `active.contains_key`
        // Admit or `spawning_child` Park returns first, so this function
        // is false-or-never-called at send time and the send parks.
        // Re-note from live plus restored completed even while the rejected
        // child is still in pending/active, so a call from
        // `handle_resolved_send` before Admit/Park/Wake can set the hold.
        // Not 17:17: the return is still the 18:00 three-set (hold AND
        // completed AND live). `rejected_deferred_must_restore` is already
        // false after restore; do not require it.
        if self.live_run_ids.contains(id) && self.completed.contains_key(id) {
            self.note_failed_wake_teardown_hold(id);
        }
        self.release_failed_wake_holds_for_gone_runners();
        let tearing_down = self.hold_failed_wake_teardown.contains(id)
            && self.completed.contains_key(id)
            && self.live_run_ids.contains(id);
        // 18:00 three-set is unchanged. Answering the spawn-ready continue
        // here is NotActive, not a parked send that never lets finish run.
        if tearing_down {
            self.spawn_ready.reject_terminal(id);
        } else if !self.live_run_ids.contains(id) {
            // `"after teardown"`: three-set false and live gone. Clear leftover
            // `REJECTED_DEFERRED_STARTS` in this write set (release helper
            // calls the existing `pub(crate)` wrapper). `handle_resolved_send`
            // hits this before `start_child` re-inserts live and before drain
            // `drop_rejected_stashed_drain_runs`. Do not edit `wake_reject.rs`.
            self.release_failed_wake_leftover_after_runner_return(id);
        }
        tearing_down
    }

    /// Skip-15 Start-admission `admit_spawn_ready_messages` answers the
    /// parked oneshot Accepted before `SettleDeferredStart`. A deferred-
    /// admission wake must stay parked until settle: commit admits
    /// Accepted. While the 18:00 three-set is live, `reject_terminal` the
    /// spawn-ready continue instead of leaving it parked so finish never
    /// runs. After that three-set is false, do not gate on
    /// `rejected_deferred_must_restore`: settle `is_committed: false` leaves
    /// that mark, and the later `"after teardown"` ordinary Started admit
    /// must stay Accepted. Occupancy on `self` does not hold that oneshot.
    /// Do not widen the 18:00 three-set; ordinary completed-child wakes are
    /// not marked and are not uncommitted.
    pub(super) fn failed_wake_teardown_blocks_spawn_ready_admit(&mut self, id: &str) -> bool {
        // Keep 18:00 three-set unpark of too-early continue via
        // `reject_terminal` while tearing down. Do this before leftover
        // uncommitted so a parked continue cannot stall finish.
        if self.failed_wake_runner_still_tearing_down(id) {
            return true;
        }
        // Skip-15: park a deferred-admission wake until settle while the
        // runner has not returned. After `drop_live_run_id`, live is gone
        // and uncommitted is cleared; do not keep parking the later
        // `"after teardown"` ordinary Started admit. Do not gate on
        // `rejected_deferred_must_restore` (teardown-16). Spawn-ready admit
        // of that retry also releases leftover reject identity here so drain
        // cannot re-drop it if this path ran without the send-time else.
        if !self.live_run_ids.contains(id) {
            self.release_failed_wake_leftover_after_runner_return(id);
            return false;
        }
        self.uncommitted_deferred_wakes.contains(id)
    }

    /// Live failed-wake runners still count as active until `drop_live_run_id`
    /// (count zero). `RegistryCounts` is `&self` and cannot re-note hold.
    /// After the retry `started()`, `drop_rejected_stashed_drain_runs` can
    /// restore `completed` and drop the live child without
    /// `note_failed_wake_teardown_hold` (`wake_reject.rs:206-208`). Hold may
    /// already be empty from the first `drop_live_run_id`. Occupancy still
    /// follows `live_run_ids` plus `completed` or hold, not hold alone, and
    /// the cancelled-retry occupancy on `self` until this count is sampled.
    /// A drain-stashed Ready row is not gone while `live_run_ids` still has
    /// the id. Do not treat `runs.iter()` empty as gone while the runner is
    /// still waiting on finish. Keep refuse stays the 18:00 three-set.
    pub(super) fn tearing_down_wake_run_count(&self) -> usize {
        let live = self
            .live_run_ids
            .iter()
            .filter(|id| {
                !self.pending.contains_key(*id)
                    && !self.active.contains_key(*id)
                    && (self.hold_failed_wake_teardown.contains(*id)
                        || self.completed.contains_key(*id))
            })
            .count();
        live + self.cancelled_retry_occupancy_count()
    }
}
