//! Outer-ancestor completed-child wakes keep the continue parked.
//!
//! Drain Start-admission (`acknowledge_initial` Accepted) answers the live
//! oneshot this turn. An outer ancestor is in the spawner chain and is not
//! the direct spawner. That continue stays parked until spawn_ready admits
//! after start. Root and direct-spawner wakes still drain.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// True when `sender_session` is an outer ancestor of `subagent_id`.
    pub(super) fn sender_is_outer_ancestor(&self, subagent_id: &str, sender_session: &str) -> bool {
        self.graph.is_ancestor(subagent_id, sender_session)
            && self.graph.direct_spawner(subagent_id) != Some(sender_session)
    }

    /// Parked continue after a completed-child Start. Skip drain-admit when
    /// the sender is an outer ancestor so the continue oneshot stays held.
    pub(super) fn drain_completed_wake_unless_outer_ancestor(
        &mut self,
        subagent_id: &str,
        sender_session: &str,
    ) {
        if self.sender_is_outer_ancestor(subagent_id, sender_session) {
            return;
        }
        self.drain_internal_until_skipped_metadata_note(subagent_id);
    }
}
