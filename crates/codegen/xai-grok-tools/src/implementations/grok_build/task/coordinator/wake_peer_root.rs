//! Peer-root completed-child wake reaches another root's child.
//!
//! `peer_root_reaches_another_roots_child_in_every_state` sends from a
//! `RootSession` that does not own the child's lineage. Active and pending
//! admit that sender (`RootSession` is owned). Completed `can_wake` used
//! to require lineage or `ResolvedTarget` only; a peer then
//! `NotFoundOrNotOwned` and `try_recv` is ready (`"completed"` at
//! `root_targets_tests.rs:353`). This helper authorizes that peer the
//! same way as other states and keeps the Start continue parked. Skip-15
//! Start-admission (`acknowledge_initial` Accepted) must not answer it
//! this turn. Ordinary Ok still `begin_terminalization` (20:35).
//! Failed-wake hold stays the 18:00 three-set. This module does not send
//! every completed run through restore (19:54 hang). Do not skip-8/9/13.
//! Do not lengthen 45s.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::ActiveMessageSenderContext;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// True when `session_id` is a resident root that is not this child's
    /// root session. That sender is a peer, not a parent.
    pub(super) fn sender_session_is_peer_root(&self, subagent_id: &str, session_id: &str) -> bool {
        self.graph.contains(subagent_id) && self.graph.root_session(subagent_id) != Some(session_id)
    }

    /// Completed child is reachable from a peer root the same way as
    /// active/pending (`admit_active_message` treats `RootSession` as owned).
    pub(super) fn peer_root_may_wake_completed(
        &self,
        subagent_id: &str,
        context: &ActiveMessageSenderContext,
    ) -> bool {
        let ActiveMessageSenderContext::RootSession { session_id } = context else {
            return false;
        };
        self.completed.get(subagent_id).is_some_and(|child| {
            !child.request.owner.is_workflow()
                && self.sender_session_is_peer_root(subagent_id, session_id)
        })
    }

    /// After Start parks the continue, a peer root must stay parked.
    /// Do not `acknowledge_initial`. Do not identity-authority drain (that
    /// helper still sets `draining_wake_id`). Parent / granted / typed-Agent
    /// identity-authority park stays `hold_target_resolution_completed_continue`.
    /// Actor skip-metadata admit stays `admit_continue_oneshot_after_send`.
    pub(super) fn hold_peer_root_completed_continue(
        &mut self,
        subagent_id: &str,
        sender_session: &str,
    ) {
        if self.sender_session_is_peer_root(subagent_id, sender_session) {
            return;
        }
        self.hold_target_resolution_completed_continue(subagent_id, sender_session);
    }
}
