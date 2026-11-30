//! Unpublished completion continue stays `NotActiveOrFinalizing`.
//!
//! After a completed child is inserted and before terminal publish, a send
//! parks in `pending_wakes`. Skip-15 Start-admission (`acknowledge_initial`
//! Accepted) must not answer that continue, and `handle_terminal_published`
//! must not `Wake` it. Refuse those parked oneshots before
//! `handle_resolved_send` Wake: publish calls
//! `refuse_unpublished_completion_continue` before granted-legacy replay /
//! default-root take-and-Wake; send calls
//! `refuse_unpublished_continue_before_send` before
//! `handle_send_active_message`. skip-21 Accepts `has_initial_continue`
//! without skip-10; that Accept must not run on this continue, so refuse
//! returns `None` before `handle_send_active_message` Wake. After publish,
//! a Start-parked `spawn_ready` continue of that same never-started
//! completion still receives `NotActiveOrFinalizing` (not only skip-15).
//! Ordinary Ok still `begin_terminalization` (20:35). Failed-wake hold
//! stays the 18:00 three-set. This module does not send every completed
//! run through restore (19:54 hang). Ordinary completed-child wakes still
//! wait for Started `admit_spawn_ready_messages`.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::active_message::ActiveMessageIngress;
use crate::implementations::grok_build::task::coordinator_state::{
    ChildControl, ChildRunner, CompletedChild,
};
use crate::implementations::grok_build::task::types::ActiveAgentMessageOutcome;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Completed row exists and terminal is not published yet.
    fn completion_is_unpublished(&self, id: &str) -> bool {
        self.completed.get(id).is_some_and(|completed| {
            !completed
                .terminal_published
                .load(std::sync::atomic::Ordering::Acquire)
        })
    }

    /// Prior completion that never reached Started. Pending finish stores
    /// an empty `effective_model_id`. Ordinary started-then-completed wakes
    /// keep a model id and stay eligible for Started admit.
    fn unpublished_never_started_failure(completed: &CompletedChild) -> bool {
        !completed.result.success && completed.effective_model_id.is_empty()
    }

    fn unpublished_completion_record(&self, id: &str) -> Option<&CompletedChild> {
        self.pending
            .get(id)
            .and_then(|child| child.wake_of.as_ref())
            .map(|displaced| displaced.completed.as_ref())
            .or_else(|| self.completed.get(id))
    }

    /// Never-started unpublished completion: refuse the oneshot, do not Wake.
    /// Named gate is `unpublished_never_started_failure`. `complete_first`
    /// prior is `success: true` with empty model and is also this, so skip-21
    /// cannot Accept the Wake Start. Skip-noted continues and ordinary
    /// started-then-completed wakes (non-empty model id) are not this.
    fn unpublished_completion_must_refuse(&self, id: &str) -> bool {
        if self.child_noted_skipped_metadata(id) {
            return false;
        }
        let Some(completed) = self.unpublished_completion_record(id) else {
            return false;
        };
        if Self::unpublished_never_started_failure(completed) {
            return true;
        }
        completed.effective_model_id.is_empty()
    }

    /// Pending wake of a completed child that has not skipped metadata.
    /// Skip-15 Start-admission would Accepted this continue.
    fn unpublished_wake_continue_must_not_accept(&self, id: &str) -> bool {
        if self.child_noted_skipped_metadata(id) {
            return false;
        }
        self.pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some() && !child.admit_continue_on_finish)
            || self.completion_is_unpublished(id)
            || self.unpublished_completion_must_refuse(id)
    }

    /// Answer parked unpublished continues `NotActiveOrFinalizing` before
    /// any `handle_resolved_send` Wake of those same oneshots.
    /// `wake_eligible` is taken only to keep resolve from returning `Wake`;
    /// this helper pushes that field back. Ordinary started-then-completed
    /// unpublished parks (non-empty model id) stay for default-root replay.
    fn refuse_unpublished_pending_wakes(&mut self, id: &str) {
        if !self.unpublished_completion_must_refuse(id) {
            return;
        }
        let parked = self.pending_wakes.remove(id).unwrap_or_default();
        let prior_eligible = self.completed.get(id).map(|child| child.wake_eligible);
        if let Some(child) = self.completed.get_mut(id) {
            child.wake_eligible = false;
        }
        for pending in parked {
            let _ = pending
                .ingress
                .request
                .respond_to
                .send(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
        }
        if let (Some(eligible), Some(child)) = (prior_eligible, self.completed.get_mut(id)) {
            child.wake_eligible = eligible;
        }
    }

    /// Start-parked `spawn_ready` continue of an unpublished never-started
    /// failure. `reject_spawn_ready_ids` skips while `draining_wake_id`
    /// matches, so this helper answers `NotActiveOrFinalizing` itself.
    fn refuse_unpublished_spawn_ready_continue(&mut self, id: &str) {
        if !self.unpublished_completion_must_refuse(id) {
            return;
        }
        if self.draining_wake_id.as_deref() == Some(id) {
            self.draining_wake_id = None;
        }
        for parked in self.spawn_ready.take(id) {
            parked.reply(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
        }
    }

    /// After refusing the Start-parked oneshot, put the prior Completed
    /// snapshot back so query still sees it. Take only a live displaced
    /// wake, not the abort stash (a second restore would clone that stash).
    /// Do not restore ordinary started-then-completed wakes (19:54 hang).
    fn restore_unpublished_start_if_needed(&mut self, id: &str) {
        if !self.unpublished_completion_must_refuse(id) {
            return;
        }
        let displaced = if let Some(child) = self.pending.get_mut(id) {
            child.wake_of.take()
        } else if let Some(child) = self.active.get_mut(id) {
            child.deferred_wake.take()
        } else {
            None
        };
        let Some(displaced) = displaced else {
            return;
        };
        if let Some(child) = self.pending.remove(id) {
            child.cancellation.cancel();
            drop(child);
        } else if let Some(child) = self.active.remove(id) {
            child.cancellation.cancel();
            child.control.cancel();
            drop(child);
        }
        self.uncommitted_deferred_wakes.remove(id);
        self.restore_displaced_completion(displaced);
        self.running_count_changed();
    }

    /// Refuse unpublished parked continues before `handle_resolved_send`
    /// Wake. Call this at the start of `handle_terminal_published`, before
    /// granted-legacy replay and before default-root take-and-Wake.
    /// Granted-legacy and ordinary started-then-completed unpublished parks
    /// stay for replay (`unpublished_completion_must_refuse` is false:
    /// those rows keep a model id). Start-parked `spawn_ready` of a
    /// never-started completion is answered `NotActiveOrFinalizing` here,
    /// not only skip-15.
    pub(super) fn refuse_unpublished_completion_continue(&mut self, subagent_id: String) {
        let is_blocked = self.completed.get(&subagent_id).is_some_and(|completed| {
            let parent_session_id = &completed.request.parent_session_id;
            self.spawn_blocked_sessions.contains(parent_session_id)
                || self.teardown_drains.contains_key(parent_session_id)
        });
        if is_blocked {
            self.reject_pending_wakes_for_id(&subagent_id);
            return;
        }
        self.refuse_unpublished_pending_wakes(&subagent_id);
        self.refuse_unpublished_spawn_ready_continue(&subagent_id);
        self.restore_unpublished_start_if_needed(&subagent_id);
        self.admit_continue_unless_unpublished(&subagent_id);
    }

    /// Call immediately before `handle_send_active_message`. When this id
    /// is an unpublished never-started completion (named failure gate, or
    /// `complete_first` empty model), reply `NotActiveOrFinalizing` and
    /// return `None` so the caller skips Wake and skip-21 cannot Accept
    /// `has_initial_continue`. Ordinary started-then-completed continues
    /// return the ingress unchanged and still Accepted after Started admit.
    pub(super) fn refuse_unpublished_continue_before_send(
        &mut self,
        id: &str,
        ingress: ActiveMessageIngress,
    ) -> Option<ActiveMessageIngress> {
        if !self.unpublished_completion_must_refuse(id) {
            return Some(ingress);
        }
        let _ = ingress
            .request
            .respond_to
            .send(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
        self.refuse_unpublished_pending_wakes(id);
        self.refuse_unpublished_spawn_ready_continue(id);
        self.restore_unpublished_start_if_needed(id);
        None
    }

    /// After a non-unpublished `handle_send_active_message`, skip-15
    /// drain-admit is too wide for a never-started failure that still
    /// slipped through. Skip-noted and ordinary started wakes still
    /// drain-admit.
    pub(super) fn admit_continue_unless_unpublished(&mut self, subagent_id: &str) {
        if self.unpublished_wake_continue_must_not_accept(subagent_id) {
            if self.unpublished_completion_must_refuse(subagent_id) {
                self.refuse_unpublished_pending_wakes(subagent_id);
                self.refuse_unpublished_spawn_ready_continue(subagent_id);
                self.restore_unpublished_start_if_needed(subagent_id);
            }
            return;
        }
        self.admit_continue_oneshot_after_send(subagent_id);
    }
}
