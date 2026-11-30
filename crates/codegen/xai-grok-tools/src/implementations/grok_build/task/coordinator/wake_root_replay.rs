//! Root wake replay keeps the pending key and granted senders' incarnation hold.
//!
//! `root_wake_replay_keeps_the_incarnation_granted_senders_hold` parks one
//! root send plus cap granted Agent sends on a never-started eligible
//! completion. `handle_terminal_published` must Start that root into
//! `pending` (`IDS[3]`) and leave the granted pair permits on the
//! incarnation they already hold. Refuse-unpublished of a never-started
//! failure takes `pending_wakes` and restores the Completed snapshot, so
//! `pending.contains_key` is false. Reenter-first plus default-root
//! never-started refuse would undo that Start: after mixed replay,
//! `pending` holds the id and leftover granted rows still sit on
//! `pending_wakes`; dispatch refuse restores the snapshot. Callers must
//! not refuse unpublished while
//! `root_replay_holds_the_incarnation_granted_senders_pending` is true.
//! Default-root `handle_resolved_send` of the granted sends Starts or
//! Fails and drops a live permit. Push granted sends back onto
//! `pending_wakes` on that shared key; resolve the root with
//! `Some(shared)` so replay does not mint. Ordinary Ok still
//! `begin_terminalization` (20:35). Failed-wake hold stays the 18:00
//! three-set. This module does not send every completed run through
//! restore (19:54 hang). Granted-legacy after-publish stays `[2]`.

use super::SubagentCoordinator;
use super::wake::PendingWake;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;
use crate::implementations::grok_build::task::types::ActiveMessageSenderContext;

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn pending_wake_is_root_sender(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::RootSession { .. }
        )
    }

    fn pending_wake_is_granted_sender(pending: &PendingWake) -> bool {
        matches!(
            pending.ingress.request.sender_context,
            ActiveMessageSenderContext::GrantedChild { .. }
        )
    }

    pub(super) fn parked_wakes_are_root_and_granted(&self, subagent_id: &str) -> bool {
        self.pending_wakes.get(subagent_id).is_some_and(|pending| {
            pending.iter().any(Self::pending_wake_is_root_sender)
                && pending.iter().any(Self::pending_wake_is_granted_sender)
        })
    }

    /// Mixed replay already Started this id into `pending` and pushed the
    /// granted senders back onto `pending_wakes`. Default-root never-started
    /// refuse would take those rows and restore the Completed snapshot.
    pub(super) fn root_replay_holds_the_incarnation_granted_senders_pending(
        &self,
        subagent_id: &str,
    ) -> bool {
        self.pending.contains_key(subagent_id)
            && self.pending_wakes.get(subagent_id).is_some_and(|pending| {
                !pending.is_empty() && pending.iter().any(Self::pending_wake_is_granted_sender)
            })
    }

    /// Replay a mixed root-plus-granted park so `pending` keeps this id and
    /// granted senders keep their pair permits. Callers that take
    /// `pending_wakes` must push the granted sends back; a take without that
    /// push drops the hold. `handle_resolved_send` of those granted sends is
    /// not that push. After this Start,
    /// `root_replay_holds_the_incarnation_granted_senders_pending` is true:
    /// do not refuse unpublished (that restore drops `IDS[3]`). Non-mixed
    /// parks still refuse unpublished continues and granted-legacy /
    /// default-root replay.
    pub(super) fn replay_root_wake_keeps_the_incarnation_granted_senders_hold(
        &mut self,
        subagent_id: String,
    ) {
        if !self.parked_wakes_are_root_and_granted(&subagent_id) {
            self.refuse_unpublished_completion_continue(subagent_id.clone());
            self.replay_granted_legacy_wakes_keep_one_pair_incarnation(subagent_id);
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
        let pending = self.pending_wakes.remove(&subagent_id).unwrap_or_default();
        let (roots, held): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(Self::pending_wake_is_root_sender);
        // Granted (and any non-root) already hold pair permits on this key.
        // Push them back before root Start. Do not `handle_resolved_send`:
        // that Starts or Fails and drops a live permit.
        let shared = held.first().map(|pending| pending.incarnation.clone());
        if !held.is_empty() {
            let kept = held
                .into_iter()
                .map(|mut parked| {
                    if let Some(ref key) = shared {
                        parked.incarnation = key.clone();
                    }
                    parked
                })
                .collect();
            self.pending_wakes.insert(subagent_id.clone(), kept);
        }
        for root in roots {
            let incarnation = shared.as_ref().unwrap_or(&root.incarnation);
            let (decision, _) =
                self.resolve_active_message_target(&root.ingress.request, Some(incarnation));
            self.handle_resolved_send(decision, root.route, root.quota_admission, root.ingress);
        }
    }
}
