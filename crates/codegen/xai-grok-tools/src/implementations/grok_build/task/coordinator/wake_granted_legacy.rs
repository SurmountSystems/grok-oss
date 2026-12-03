//! Granted-legacy completed-child wakes keep one pair incarnation.
//!
//! Two `ChildId` / `Address` granted sends park before terminal publish on
//! the one minted wake key. `handle_terminal_published` must keep them on
//! that same key. Taking `pending_wakes` and never pushing those sends
//! drops pair permits. Pushing them through `handle_resolved_send` Starts
//! the first wake: `spawn_ready` holds `initial_message_id`, and
//! `acknowledge_initial` `take`s that pair permit without pushing it
//! (`[1]` at line 500). The second send then `Fail`s after
//! `take_completed_snapshot_for_target_wake` and drops its permit. Push
//! each send back onto `pending_wakes` on the first parked key so both
//! permits stay (`[2]`) and two later sends fill the cap of 4. Ordinary
//! Ok still `begin_terminalization` (20:35). Failed-wake hold stays the
//! 18:00 three-set. This module does not send every completed run through
//! restore (19:54 hang).

use super::SubagentCoordinator;
use super::wake::PendingWake;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::{
    ActiveMessageSenderContext, ActiveMessageTarget,
};

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn pending_wake_is_granted_legacy(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::GrantedChild { .. }
        ) && matches!(
            pending.ingress.request.request.target(),
            ActiveMessageTarget::ChildId(_) | ActiveMessageTarget::Address(_)
        )
    }

    /// Replay parked granted-legacy wakes onto the incarnation they already
    /// hold. Callers that take `pending_wakes` must push each send back onto
    /// that map; a take without that push drops the pair permit.
    /// `handle_resolved_send` is not that push: it Starts the first wake and
    /// drops a live permit (`acknowledge_initial` `take`, or `Fail` after
    /// completed is taken).
    pub(super) fn replay_granted_legacy_wakes_keep_one_pair_incarnation(
        &mut self,
        subagent_id: String,
    ) {
        let is_blocked = self.completed.get(&subagent_id).is_some_and(|completed| {
            let parent_session_id = &completed.request.parent_session_id;
            self.spawn_blocked_sessions.contains(parent_session_id)
                || self.teardown_drains.contains_key(parent_session_id)
        });
        if is_blocked {
            self.reject_pending_wakes_for_id(&subagent_id);
            return;
        }
        let pending = self.pending_wakes.remove(&subagent_id).unwrap_or_default();
        let Some(shared) = pending
            .first()
            .filter(|_| pending.iter().all(Self::pending_wake_is_granted_legacy))
            .map(|pending| pending.incarnation.clone())
        else {
            if !pending.is_empty() {
                self.pending_wakes.insert(subagent_id.clone(), pending);
            }
            self.dispatch_default_root_parked_wakes(subagent_id);
            return;
        };
        // First parked wake minted this key. Push every taken send back onto
        // it. Do not `handle_resolved_send`: Start parks the first continue
        // with `initial_message_id`, and `acknowledge_initial` takes that
        // pair permit and never pushes it. Skip-metadata admit stays
        // `admit_continue_oneshot_after_send` on the actor send path.
        let kept = pending
            .into_iter()
            .map(|mut parked| {
                parked.incarnation = shared.clone();
                parked
            })
            .collect();
        self.pending_wakes.insert(subagent_id, kept);
    }
}
