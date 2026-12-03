//! Default-root park, wake, and promotion after terminal publish.
//!
//! `default_root_seam_replays_existing_park_wake_and_promotion_paths`
//! clears installed root controls, then replays unpublished park, publish,
//! and promotion. Parked `pending_wakes` must re-enter resolve and
//! `handle_resolved_send` so a completed child lands in `pending`. Uniform
//! granted Agent parks (`GrantedChild` + `ActiveMessageTarget::Agent`)
//! belong to granted-resolution reenter: do not Accept `spawn_ready` here.
//! Started `acknowledge_initial` answers the first oneshot; the second is
//! next-turn admission. Accept at publish finishes that oneshot and the
//! wait at `active_message_tests.rs:370` times out. Granted-legacy
//! ChildId/Address parks stay on `pending_wakes`. Mixed root-plus-granted
//! stays root-replay. Skip-15 never-started unpublished stays refuse.
//! Ordinary Ok still `begin_terminalization` (20:35). Failed-wake hold
//! stays the 18:00 three-set. This module does not send every completed
//! run through restore (19:54 hang). Do not skip-8/9/13. Do not lengthen
//! 45s.

use super::SubagentCoordinator;
use super::wake::PendingWake;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::{
    ActiveAgentMessageOutcome, ActiveMessageSenderContext, ActiveMessageTarget,
};

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn default_root_seam_is_root_sender(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::RootSession { .. }
        )
    }

    fn default_root_seam_is_granted_sender(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::GrantedChild { .. }
        )
    }

    fn default_root_seam_is_granted_legacy(pending: &PendingWake) -> bool {
        Self::default_root_seam_is_granted_sender(pending)
            && matches!(
                pending.ingress.request.request.target(),
                ActiveMessageTarget::ChildId(_) | ActiveMessageTarget::Address(_)
            )
    }

    fn default_root_seam_is_granted_agent(pending: &PendingWake) -> bool {
        Self::default_root_seam_is_granted_sender(pending)
            && matches!(
                pending.ingress.request.request.target(),
                ActiveMessageTarget::Agent { .. }
            )
    }

    fn parked_wakes_are_granted_legacy(&self, subagent_id: &str) -> bool {
        self.pending_wakes.get(subagent_id).is_some_and(|pending| {
            !pending.is_empty()
                && pending
                    .iter()
                    .all(Self::default_root_seam_is_granted_legacy)
        })
    }

    fn parked_wakes_are_mixed_root_and_granted(&self, subagent_id: &str) -> bool {
        self.pending_wakes.get(subagent_id).is_some_and(|pending| {
            pending.iter().any(Self::default_root_seam_is_root_sender)
                && pending
                    .iter()
                    .any(Self::default_root_seam_is_granted_sender)
        })
    }

    fn parked_wakes_are_uniform_granted_agent(&self, subagent_id: &str) -> bool {
        self.pending_wakes.get(subagent_id).is_some_and(|pending| {
            !pending.is_empty() && pending.iter().all(Self::default_root_seam_is_granted_agent)
        })
    }

    fn parked_wakes_are_uniform_root(&self, subagent_id: &str) -> bool {
        self.pending_wakes.get(subagent_id).is_some_and(|pending| {
            !pending.is_empty() && pending.iter().all(Self::default_root_seam_is_root_sender)
        })
    }

    /// After terminal publish, dispatch leftover parked default-root wakes
    /// into the live resolve/send path so Start can push the Completed
    /// snapshot onto `pending.wake_of`. A take that never pushes drops the
    /// prior completion. Blocked sessions still refuse. Skip-15 continue
    /// stay parked via the unpublished helper. Uniform granted Agent parks
    /// belong to granted-resolution reenter: do not Accept `spawn_ready`
    /// here. Empty leftover after that reenter is not a Start Accept.
    /// Other leftover Start continues are answered here; Park rows are
    /// pushed back so promote can admit.
    pub(super) fn dispatch_default_root_parked_wakes(&mut self, subagent_id: String) {
        let is_blocked = self.completed.get(&subagent_id).is_some_and(|completed| {
            let parent_session_id = &completed.request.parent_session_id;
            self.spawn_blocked_sessions.contains(parent_session_id)
                || self.teardown_drains.contains_key(parent_session_id)
        });
        if is_blocked {
            self.refuse_unpublished_completion_continue(subagent_id);
            return;
        }
        if self.never_started_unpublished_prior(&subagent_id)
            && !self.child_noted_skipped_metadata(&subagent_id)
        {
            self.refuse_unpublished_completion_continue(subagent_id);
            return;
        }
        if self.parked_wakes_are_granted_legacy(&subagent_id) {
            self.replay_granted_legacy_wakes_keep_one_pair_incarnation(subagent_id);
            return;
        }
        if self.parked_wakes_are_mixed_root_and_granted(&subagent_id) {
            self.replay_root_wake_keeps_the_incarnation_granted_senders_hold(subagent_id);
            return;
        }
        if self.parked_wakes_are_uniform_granted_agent(&subagent_id) {
            return;
        }
        if self.parked_wakes_are_uniform_root(&subagent_id) {
            self.reenter_root_and_granted_resolution_after_publication(subagent_id);
            return;
        }
        if !self
            .pending_wakes
            .get(&subagent_id)
            .is_some_and(|pending| !pending.is_empty())
        {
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
        self.refuse_unpublished_completion_continue(subagent_id.clone());
        self.answer_default_root_seam_parked_continue(&subagent_id);
    }

    /// Answer only the Start continue (`initial_message_id`). Park rows
    /// stay for promote -> `admit_spawn_ready_messages` so the second send
    /// becomes the admission the named replay `recv`s. Take-all Accept
    /// would finish that oneshot and leave `recv_with_timeout` waiting.
    /// Clearing `has_initial_continue` also stops the later take-all from
    /// consuming those Park rows. Queued concurrent-limit, 18:00 teardown,
    /// and never-started unpublished stay parked / NotActive.
    fn answer_default_root_seam_parked_continue(&mut self, subagent_id: &str) {
        if self.queued.contains_id(subagent_id) {
            return;
        }
        if self.failed_wake_runner_still_tearing_down(subagent_id) {
            return;
        }
        if self.never_started_unpublished_prior(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
        {
            return;
        }
        if !self.spawn_ready.has_initial_continue(subagent_id) {
            return;
        }
        let parked = self.spawn_ready.take(subagent_id);
        for parked in parked {
            if parked.initial_message_id.is_some() && parked.respond_to.is_some() {
                let message_id = parked
                    .initial_message_id
                    .clone()
                    .unwrap_or_else(|| format!("parent-agent-message-{}", uuid::Uuid::now_v7()));
                parked.reply(ActiveAgentMessageOutcome::Accepted { message_id });
            } else {
                self.spawn_ready.push(parked);
            }
        }
    }
}
