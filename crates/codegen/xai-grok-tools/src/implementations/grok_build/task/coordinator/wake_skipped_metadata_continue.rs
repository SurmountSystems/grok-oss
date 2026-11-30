//! ChannelBackend continue after skipped start-metadata is Accepted.
//!
//! skip-19 sent Accepted on `pending_wakes` after skip-10. The named
//! ChannelBackend send parks a fresh oneshot in `spawn_ready` (`Wake`
//! Start `initial_message_id` + `respond_to`). skip-21 Accept-without-
//! skip-10 on every `has_initial_continue` also Accepted setup-fail
//! (`wake.rs:235`) and unpublished (`wake.rs:591`). Harvest treats
//! named skip as setup-fail (`pending.wake_of` without skip-10) and
//! can `NotActiveOrFinalizing` that oneshot. Arm started-then-completed
//! `ShellCompletionData` so harvest skips, then `spawn_ready.take` +
//! `reply(Accepted)` without skip-10. Do not restore skip-8/9/13.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::active_message::ActiveMessageIngress;
use crate::implementations::grok_build::task::coordinator_state::{ChildRunner, CompletedChild};
use crate::implementations::grok_build::task::types::{
    ActiveAgentMessageOutcome, ActiveMessageTarget,
};

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn skipped_metadata_accepted_outcome() -> ActiveAgentMessageOutcome {
        ActiveAgentMessageOutcome::Accepted {
            message_id: format!("parent-agent-message-{}", uuid::Uuid::now_v7()),
        }
    }

    /// Live ChannelBackend continue ids that skip-18 peek missed: parked
    /// `pending_wakes`, skip-10 ids, and spawn_ready initial continues.
    pub(super) fn skipped_metadata_continue_oneshot_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.pending_wakes.keys().cloned().collect();
        ids.extend(self.skipped_metadata_wake_ids.iter().cloned());
        for parked in self.spawn_ready_initial_continue_ids() {
            ids.push(parked);
        }
        ids.sort();
        ids.dedup();
        ids
    }

    fn spawn_ready_initial_continue_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for id in self.pending.keys() {
            if self.spawn_ready.has_initial_continue(id) {
                ids.push(id.clone());
            }
        }
        for id in self.active.keys() {
            if self.spawn_ready.has_initial_continue(id) {
                ids.push(id.clone());
            }
        }
        for id in &self.live_run_ids {
            if self.spawn_ready.has_initial_continue(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    /// Arm before a later ChannelBackend continue so
    /// `fresh_continue_targets_skipped_metadata_wake` matches inside
    /// `handle_send_active_message` and that send is Accepted without a
    /// harvest `NotActiveOrFinalizing` race. Skip-19 armed only while
    /// answering `pending_wakes`, which is the wrong oneshot.
    pub(super) fn arm_admit_continue_on_finish(&mut self, subagent_id: &str) {
        // `child_noted_skipped_metadata` also looks at this set. Insert so
        // a completed-only prior (before `handle_send` parks `wake_of`)
        // still notes, and unpublished refuse does not NotActive the
        // ChannelBackend oneshot. Not a skip-10 wait.
        self.skipped_metadata_wake_ids
            .insert(subagent_id.to_owned());
        if let Some(child) = self.pending.get_mut(subagent_id) {
            child.admit_continue_on_finish = true;
        }
        if let Some(child) = self.active.get_mut(subagent_id) {
            child.admit_continue_on_finish = true;
        }
    }

    /// Skip-10 already landed. Arm every pending/active child on those ids
    /// so the named ChannelBackend continue matches immediately.
    pub(super) fn arm_admit_continue_on_finish_for_skipped_metadata_wakes(&mut self) {
        let ids: Vec<String> = self.skipped_metadata_wake_ids.iter().cloned().collect();
        for id in ids {
            self.arm_admit_continue_on_finish(&id);
        }
    }

    pub(super) fn never_started_unpublished_prior(&self, subagent_id: &str) -> bool {
        // complete_first is success true with an empty model, plus a snapshot.
        // `unpublished_completion_must_refuse` treats empty model as unpublished
        // regardless of success. Requiring `!success` here armed that prior as
        // named skip and defeated refuse.
        let empty_model = |model: &str| model.is_empty();
        self.pending
            .get(subagent_id)
            .and_then(|child| child.wake_of.as_ref())
            .is_some_and(|displaced| empty_model(&displaced.completed.effective_model_id))
            || self
                .completed
                .get(subagent_id)
                .is_some_and(|child| empty_model(&child.effective_model_id))
    }

    /// Ordinary started-then-completed prior (named skip leftover).
    /// complete_first is success true with an empty model plus a snapshot
    /// and must not match. Named leftover is a failed metadata write
    /// that still has prior durable artifacts (a real model after
    /// Started). Do not key this on `completed.result.success` only:
    /// leftover fail is still named skip, and success-true empty-model
    /// complete_first is not. Arm this discriminator *before*
    /// unpublished refuse (`handle_named_skip_channel_backend_continue_send`).
    fn started_then_completed_prior(completed: &CompletedChild) -> bool {
        // complete_first: success true, empty model, snapshot Some.
        // Named leftover: failed metadata write, non-empty model (durable
        // artifacts after Started). Empty model is unpublished /
        // setup-fail, not named skip, even when success is true.
        !completed.effective_model_id.is_empty()
    }

    /// Ordinary `run_shell_child` that finished from Pending stores
    /// `effective_model_id: String::new()` (`begin_terminalization` Pending
    /// arm) and `snapshot_ref: None` (no worktree snapshot). skip-24's
    /// `started_then_completed_prior` is non-empty model only, so that
    /// leftover was treated as unpublished and refuse NotActived the
    /// ChannelBackend continue oneshot. complete_first is success true
    /// with an empty model *and* `snapshot_ref: Some(...)` and must not
    /// match. Do not change `started_then_completed_prior`.
    fn named_leftover_success_empty_model_without_complete_first_snapshot(
        completed: &CompletedChild,
    ) -> bool {
        completed.result.success
            && completed.effective_model_id.is_empty()
            && completed.snapshot_ref.is_none()
    }

    /// Failed-metadata started-wake: empty model AFTER a start.
    /// Active `begin_terminalization` copies `child.child_cwd` from
    /// Started. complete_first / unpublished never-started finish from
    /// Pending with `request.cwd` empty, so they do not match. Do not
    /// require a non-empty model: skipped metadata leaves it empty.
    /// Do not change `started_then_completed_prior`.
    fn failed_metadata_started_wake_empty_model(completed: &CompletedChild) -> bool {
        completed.effective_model_id.is_empty() && !completed.child_cwd.is_empty()
    }

    fn prior_is_started_then_completed(&self, subagent_id: &str) -> bool {
        self.pending
            .get(subagent_id)
            .and_then(|child| child.wake_of.as_ref())
            .is_some_and(|displaced| Self::started_then_completed_prior(&displaced.completed))
            || self
                .active
                .get(subagent_id)
                .and_then(|child| {
                    child
                        .deferred_wake
                        .as_ref()
                        .map(|displaced| Self::started_then_completed_prior(&displaced.completed))
                })
                .unwrap_or(false)
            || self
                .completed
                .get(subagent_id)
                .is_some_and(Self::started_then_completed_prior)
    }

    fn prior_is_named_leftover_success_empty_model_without_complete_first_snapshot(
        &self,
        subagent_id: &str,
    ) -> bool {
        self.pending
            .get(subagent_id)
            .and_then(|child| child.wake_of.as_ref())
            .is_some_and(|displaced| {
                Self::named_leftover_success_empty_model_without_complete_first_snapshot(
                    &displaced.completed,
                )
            })
            || self
                .active
                .get(subagent_id)
                .and_then(|child| {
                    child.deferred_wake.as_ref().map(|displaced| {
                        Self::named_leftover_success_empty_model_without_complete_first_snapshot(
                            &displaced.completed,
                        )
                    })
                })
                .unwrap_or(false)
            || self.completed.get(subagent_id).is_some_and(
                Self::named_leftover_success_empty_model_without_complete_first_snapshot,
            )
    }

    fn prior_is_failed_metadata_started_wake_empty_model(&self, subagent_id: &str) -> bool {
        self.pending
            .get(subagent_id)
            .and_then(|child| child.wake_of.as_ref())
            .is_some_and(|displaced| {
                Self::failed_metadata_started_wake_empty_model(&displaced.completed)
            })
            || self
                .active
                .get(subagent_id)
                .and_then(|child| {
                    child.deferred_wake.as_ref().map(|displaced| {
                        Self::failed_metadata_started_wake_empty_model(&displaced.completed)
                    })
                })
                .unwrap_or(false)
            || self
                .completed
                .get(subagent_id)
                .is_some_and(Self::failed_metadata_started_wake_empty_model)
    }

    /// Named leftover ChannelBackend continue: `ShellCompletionData`,
    /// started-then-completed prior (failed metadata write with a
    /// non-empty model / prior durable artifacts), not queued, not
    /// never-started unpublished. Setup-fail and unpublished
    /// complete_first priors are success true with an empty model *and* a
    /// snapshot and must stay NotActive. Do not key this on
    /// `completed.result.success` only. Do not use bare
    /// `has_initial_continue` (skip-21 too broad).
    pub(super) fn named_skip_channel_backend_continue_must_accept(
        &self,
        subagent_id: &str,
    ) -> bool {
        if self.queued.contains_id(subagent_id) {
            return false;
        }
        if !std::any::type_name::<R::CompletionData>().contains("ShellCompletionData") {
            return false;
        }
        // Ordinary Pending-finish leftover: success, empty model, no snapshot.
        // Do not route that through `never_started_unpublished_prior` (any
        // empty model): that was skip-24 missing THIS ChannelBackend oneshot.
        // complete_first keeps empty model *and* a snapshot and stays below.
        if self.prior_is_named_leftover_success_empty_model_without_complete_first_snapshot(
            subagent_id,
        ) {
            return true;
        }
        // Failed-metadata started-wake: empty model AFTER a start (`child_cwd`
        // from Started). skip-25 extra helper required snapshot None and
        // `started_then_completed_prior` required a non-empty model, so this
        // leftover was unpublished and refuse won. complete_first Pending
        // cwd is empty and stays below.
        if self.prior_is_failed_metadata_started_wake_empty_model(subagent_id) {
            return true;
        }
        if self.never_started_unpublished_prior(subagent_id) {
            return false;
        }
        self.prior_is_started_then_completed(subagent_id)
            || self.child_noted_skipped_metadata(subagent_id)
    }

    /// Arm before unpublished refuse and setup-fail harvest so
    /// `child_noted_skipped_metadata` is true (`skipped_metadata_wake_ids`
    /// plus `admit_continue_on_finish`) without waiting skip-10. Harvest
    /// then does not treat named skip as setup-fail. Setup-fail /
    /// unpublished complete_first (success true, empty model, snapshot)
    /// priors are not armed, so refuse still NotActives those oneshots.
    pub(super) fn arm_named_skip_channel_backend_continue(&mut self, subagent_id: &str) {
        if !self.named_skip_channel_backend_continue_must_accept(subagent_id) {
            return;
        }
        self.arm_admit_continue_on_finish(subagent_id);
    }

    /// ChannelBackend oneshot `handle_send_active_message` just parked in
    /// `spawn_ready` (Wake Start or a later continue). Named skip and
    /// skip-10 `reply` Accepted on that ChannelBackend `spawn_ready`
    /// oneshot, including a fresh continue that is not
    /// `has_initial_continue`. Not `pending_wakes` (skip-19). Do not
    /// Accept mere `has_initial_continue` (setup-fail / unpublished).
    /// Do not call 18:00 first: that `reject_terminal`s the named
    /// oneshot. Queued concurrent-limit and never-started unpublished
    /// stay parked / NotActive. 18:00 still holds non-named-skip.
    /// Taken `spawn_ready` rows are always `reply`'d (not dropped).
    pub(super) fn answer_channel_backend_continue_after_send(&mut self, subagent_id: &str) {
        if self.queued.contains_id(subagent_id) {
            return;
        }
        let named_skip = self.named_skip_channel_backend_continue_must_accept(subagent_id);
        // Empty-model complete_first must not Accept even if skip ids were
        // armed. Named leftover (non-empty model, or success empty model
        // without complete_first snapshot) still takes.
        if self.never_started_unpublished_prior(subagent_id) && !named_skip {
            return;
        }
        if !named_skip && !self.child_noted_skipped_metadata(subagent_id) {
            let _ = self.failed_wake_runner_still_tearing_down(subagent_id);
            return;
        }
        self.arm_admit_continue_on_finish(subagent_id);
        for mut parked in self.spawn_ready.take(subagent_id) {
            let Some(respond_to) = parked.respond_to.take() else {
                continue;
            };
            let message_id = parked
                .initial_message_id
                .clone()
                .unwrap_or_else(|| format!("parent-agent-message-{}", uuid::Uuid::now_v7()));
            let _ = respond_to.send(ActiveAgentMessageOutcome::Accepted { message_id });
        }
    }

    /// Accept THIS ChannelBackend `send_active_message("continue")` oneshot
    /// (the named leftover `response_rx`) before `handle_send` can Fail /
    /// NotActive it. Replace `respond_to` so Wake still parks a dummy
    /// `spawn_ready` row and the wake run still starts. complete_first
    /// unpublished / setup-fail never enter (`named_skip` is false).
    pub(super) fn accept_named_skip_channel_backend_continue_oneshot(
        &mut self,
        ingress: &mut ActiveMessageIngress,
    ) {
        let id = match ingress.request.request.target() {
            ActiveMessageTarget::ChildId(id) => id.clone(),
            ActiveMessageTarget::Agent { agent_id } => agent_id.as_str().to_owned(),
            ActiveMessageTarget::Address(_) | ActiveMessageTarget::Parent => return,
        };
        if !self.named_skip_channel_backend_continue_must_accept(&id) {
            return;
        }
        self.arm_admit_continue_on_finish(&id);
        let message_id = format!("parent-agent-message-{}", uuid::Uuid::now_v7());
        let (dummy_tx, _dummy_rx) = tokio::sync::oneshot::channel();
        let live = std::mem::replace(&mut ingress.request.respond_to, dummy_tx);
        let _ = live.send(ActiveAgentMessageOutcome::Accepted { message_id });
    }

    /// Answer the ChannelBackend continue oneshot Accepted after skip-10.
    /// Arm first so a later ChannelBackend send matches
    /// `fresh_continue_targets_skipped_metadata_wake` immediately. Then
    /// `reply` on the `spawn_ready` oneshot `handle_send` parked, even
    /// when it is not the initial continue. skip-19
    /// `pending_wakes.respond_to.send` is the wrong oneshot; those
    /// senders are still drained so they are not stuck.
    pub(super) fn acknowledge_skipped_metadata_continue(&mut self, subagent_id: &str) {
        if !self.child_noted_skipped_metadata(subagent_id) {
            if self.spawn_ready.has_initial_continue(subagent_id) {
                self.answer_channel_backend_continue_after_send(subagent_id);
            }
            return;
        }
        self.arm_admit_continue_on_finish(subagent_id);
        self.answer_channel_backend_continue_after_send(subagent_id);
        for pending in self.pending_wakes.remove(subagent_id).unwrap_or_default() {
            let _ = pending
                .ingress
                .request
                .respond_to
                .send(Self::skipped_metadata_accepted_outcome());
        }
    }
}
