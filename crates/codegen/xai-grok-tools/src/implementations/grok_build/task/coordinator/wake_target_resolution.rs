//! Completed-child wake for a resolved Agent target holds snapshot and continue.
//!
//! The target-resolution table (`agent_completed`) sends through real
//! ingress at a completed peer. Start takes the Completed row and must
//! push that snapshot onto `pending.wake_of`. Drain Start-admission
//! (`acknowledge_initial` Accepted) answers the continue this turn; the
//! table needs `try_recv` err and the id in `pending`. A take that never
//! pushes drops the prior completion. Identity-authority park stays that
//! helper. Ordinary Ok still `begin_terminalization` (20:35). Failed-wake
//! hold stays the 18:00 three-set. This module does not send every
//! completed run through restore (19:54 hang).

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{
    ChildRunner, DisplacedCompletedChild,
};

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Take the completed row for a resolved-target wake. The caller must
    /// push the returned snapshot onto `start_child` (`pending.wake_of`) or
    /// `queued.wake`. A take without that push drops the prior completion.
    pub(super) fn take_completed_snapshot_for_target_wake(
        &mut self,
        subagent_id: &str,
    ) -> Option<DisplacedCompletedChild> {
        let completed = self.completed.remove(subagent_id)?;
        self.completed_order.retain(|id| id != subagent_id);
        Some(DisplacedCompletedChild {
            completed: Box::new(completed),
        })
    }

    /// After completed-child Start parks the continue, keep it parked.
    /// Do not `acknowledge_initial`. The displaced snapshot already lives
    /// on `pending.wake_of`. Parent / peer / identity-authority sends leave
    /// `try_recv` err. Actor skip-metadata admit stays
    /// `admit_continue_oneshot_after_send`.
    pub(super) fn hold_target_resolution_completed_continue(
        &mut self,
        subagent_id: &str,
        sender_session: &str,
    ) {
        self.keep_identity_authority_continue_parked(subagent_id, sender_session);
    }
}
