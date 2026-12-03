//! Stale admission vs completed lookup preserve identity authority.
//!
//! A settled admission is bound to the child generation that entered it.
//! After finish and id reuse, that settlement is AdmissionUncertain, not
//! Accepted, and `commit_admission` is none. Completed lookup of an owned
//! id still Wake. The continue oneshot stays parked (`try_recv` err, child
//! in `pending`) until the actor skip-metadata helper admits it.
//! Drain-admit of Start-admission would Accepted that oneshot inside
//! `handle_send_active_message`. Ordinary Ok still `begin_terminalization`
//! (20:35). Failed-wake hold stays the 18:00 three-set. This module does
//! not send every completed run through restore (19:54 hang).

use super::SubagentCoordinator;
use super::active_message::ActiveChildGeneration;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Live child must be the same generation that entered this admission.
    /// Reused id is a different incarnation.
    pub(super) fn live_generation_owns_admission(
        &self,
        subagent_id: &str,
        generation: ActiveChildGeneration,
    ) -> bool {
        self.active
            .get(subagent_id)
            .is_some_and(|child| child.generation == generation)
    }

    /// After Start-admission parks the continue, keep it parked. Do not
    /// `acknowledge_initial`. Parent and direct-spawner identity-authority
    /// sends must leave `try_recv` err. Outer-ancestor skip-drain stays
    /// that helper. Skip-metadata admit is
    /// `admit_continue_oneshot_after_send` on the actor path.
    pub(super) fn keep_identity_authority_continue_parked(
        &mut self,
        subagent_id: &str,
        sender_session: &str,
    ) {
        self.draining_wake_id = Some(subagent_id.to_owned());
        if self.sender_is_outer_ancestor(subagent_id, sender_session) {
            self.drain_completed_wake_unless_outer_ancestor(subagent_id, sender_session);
        }
    }
}
