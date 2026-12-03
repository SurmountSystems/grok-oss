//! Root and granted Agent wakes reenter resolution after terminal publication.
//!
//! `root_and_granted_wakes_reenter_resolution_after_publication` parks two
//! root or granted Agent sends on a started-then-completed child while
//! unpublished. `handle_terminal_published` must resolve those parks so
//! the first Start lands in `pending` and the continue oneshot is answered
//! after Started `acknowledge_initial`. The second parks as the next turn
//! and is admitted after `admit_spawn_ready_messages`. Terminal-publication
//! Accept of every `spawn_ready` row answers the first oneshot before
//! Started and never requests admission, so `active_message_tests.rs:370`
//! times out (`Elapsed(())`). Do not Accept here. Granted-legacy
//! after-publish stays `[2]`. Mixed root-plus-granted stays root-replay.
//! Never-started unpublished stays refuse. Must-stay
//! `completed_agent_message_wakes_same_id_and_queues_next_turn` is
//! already-published send-path Started `acknowledge_initial`. Ordinary Ok
//! still `begin_terminalization` (20:35). Failed-wake hold stays the 18:00
//! three-set. Do not restore 16:24, 17:17, 100ms, idle-return, 19:54,
//! skip-8/9/13. Bound stays 45s.

use super::SubagentCoordinator;
use super::wake::PendingWake;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::{
    ActiveMessageSenderContext, ActiveMessageTarget,
};

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn pending_wake_is_root_session(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::RootSession { .. }
        )
    }

    fn pending_wake_is_granted_agent(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::GrantedChild { .. }
        ) && matches!(
            pending.ingress.request.request.target(),
            ActiveMessageTarget::Agent { .. }
        )
    }

    /// Uniform root ChildId parks, or uniform granted Agent parks. Mixed
    /// root-plus-granted is root-replay. Granted-legacy ChildId/Address
    /// stays `[2]` on `pending_wakes`.
    fn parked_wakes_are_uniform_root_or_granted_agent(&self, subagent_id: &str) -> bool {
        self.pending_wakes.get(subagent_id).is_some_and(|pending| {
            !pending.is_empty()
                && (pending.iter().all(Self::pending_wake_is_root_session)
                    || pending.iter().all(Self::pending_wake_is_granted_agent))
        })
    }

    /// Replay parked root or granted Agent wakes into resolve / send so
    /// Start can push the Completed snapshot onto `pending.wake_of`. Leave
    /// the continue in `spawn_ready`. Started `admit_spawn_ready_messages`
    /// answers the first oneshot; the second is the next-turn admission.
    /// Other parks still go through terminal-publication Accept.
    pub(super) fn reenter_root_and_granted_resolution_after_publication(
        &mut self,
        subagent_id: String,
    ) {
        // Mixed root-plus-granted is root-replay. Do not `admit_completed`:
        // leftover granted after that Start still looks never-started
        // unpublished, and refuse restores `pending` (`IDS[3]`).
        if self.parked_wakes_are_root_and_granted(&subagent_id) {
            self.replay_root_wake_keeps_the_incarnation_granted_senders_hold(subagent_id);
            return;
        }
        if self.root_replay_holds_the_incarnation_granted_senders_pending(&subagent_id) {
            return;
        }
        if !self.parked_wakes_are_uniform_root_or_granted_agent(&subagent_id)
            || self.never_started_unpublished_prior(&subagent_id)
        {
            if !self
                .pending_wakes
                .get(&subagent_id)
                .is_some_and(|pending| !pending.is_empty())
            {
                return;
            }
            self.admit_completed_wake_continue_after_terminal_publication(subagent_id);
            return;
        }
        let is_blocked = self.completed.get(&subagent_id).is_some_and(|completed| {
            let parent_session_id = &completed.request.parent_session_id;
            self.spawn_blocked_sessions.contains(parent_session_id)
                || self.teardown_drains.contains_key(parent_session_id)
        });
        if is_blocked {
            self.reject_pending_wakes_for_id(&subagent_id);
            return;
        }
        let parked = self.pending_wakes.remove(&subagent_id).unwrap_or_default();
        for pending in parked {
            let (decision, _) = self.resolve_active_message_target(
                &pending.ingress.request,
                Some(&pending.incarnation),
            );
            self.handle_resolved_send(
                decision,
                pending.route,
                pending.quota_admission,
                pending.ingress,
            );
        }
    }
}
