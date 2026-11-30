//! Cancelled-retry occupancy after reject restore drops the live child.
//!
//! `drop_rejected_stashed_drain_runs` restores `completed` and cancels the
//! retry without `note_failed_wake_teardown_hold`. Occupancy lives on `self`
//! so `RegistryCounts` still sees it after `drop_live_run_id` (biased
//! `runs.next()` before that command). Thread-local occupancy is not used:
//! the actor is `Send` and the sample can run on another worker. Keep refuse
//! stays the 18:00 three-set. First failed-wake teardown still has hold, so
//! it is not noted (line 611 stays `active == 0`).

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// After reject restore emptied pending/active, keep occupancy for a
    /// cancelled retry until `RegistryCounts`.
    pub(super) fn note_cancelled_retry_occupancy_after_rejected_drop(&mut self) {
        let ids: Vec<String> = self.live_run_ids.iter().cloned().collect();
        for id in ids {
            self.maybe_note_cancelled_retry_occupancy(&id);
        }
    }

    /// Note occupancy before `drop_live_run_id` removes live. Hold still set
    /// is the first failed-wake yield, not the cancelled retry.
    pub(super) fn maybe_note_cancelled_retry_occupancy(&mut self, id: &str) {
        let keep_occupancy = self.live_run_ids.contains(id)
            && self.completed.contains_key(id)
            && !self.hold_failed_wake_teardown.contains(id)
            && !self.pending.contains_key(id)
            && !self.active.contains_key(id)
            && self.rejected_deferred_must_restore(id);
        if keep_occupancy {
            self.cancelled_retry_occupancy.insert(id.to_owned());
        }
    }

    /// Occupancy that is no longer in `live_run_ids` / pending / active.
    /// Ids still live are counted by `tearing_down_wake_run_count`'s live
    /// filter, not here.
    pub(super) fn cancelled_retry_occupancy_count(&self) -> usize {
        self.cancelled_retry_occupancy
            .iter()
            .filter(|id| {
                !self.live_run_ids.contains(*id)
                    && !self.pending.contains_key(*id)
                    && !self.active.contains_key(*id)
            })
            .count()
    }
}
