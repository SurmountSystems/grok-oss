//! Shared restore of parked Query waiters after abort or reject insert.
//!
//! Abort's `insert_stashed_abort_prior_completed` and reject's
//! `insert_stashed_prior_completed` already answer waiters present at insert.
//! This helper catches waiters parked after that insert and before divert.
//! Abort-10 and reject-10 Query Completed meaning is unchanged (20:35
//! ordinary Ok `begin_terminalization`; 18:00 failed-wake hold).

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Blocking waiters still on this id get the restored Completed snapshot.
    pub(super) fn answer_query_waiters_with_restored_completed(&mut self, id: &str) {
        let snapshot = self.ready_snapshot(id);
        for waiter in self.waiters.remove(id).unwrap_or_default() {
            let _ = waiter.respond_to.send(snapshot.clone());
        }
    }
}
