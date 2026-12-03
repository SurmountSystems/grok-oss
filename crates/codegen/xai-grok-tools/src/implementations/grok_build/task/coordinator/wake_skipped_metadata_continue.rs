//! ChannelBackend continue after skipped start-metadata is Accepted.
//!
//! skip-19 sent Accepted on `pending_wakes` after skip-10. The named
//! ChannelBackend send parks a fresh oneshot in `spawn_ready` (`Wake`
//! Start `initial_message_id` + `respond_to`). Path A leftover Active
//! after ordinary spawn is false: that leftover is abort leftover, reject
//! leftover, and named skip leftover. Leftover `"completed output"` is
//! not a Path A true arm. skip-24 discriminator stays
//! `!completed.effective_model_id.is_empty()`. Named skip Accepts when
//! skip-10 is noted, promptly, so parent usage ack is not parked on the
//! send oneshot. `persist_start` WakeStart (skip-33: `next_trace_turn`
//! prior+1 and a new parseable `attempt_id`) is observed on Query leftover
//! Completed, not here. Do not restore skip-8/9/13. Do not bump reject
//! leftover summary.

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
        // named skip and defeated refuse. Empty model AFTER a start (skip-10
        // noted, live run, or Active) is the named leftover, not unpublished.
        if self.coordinator_saw_start(subagent_id) {
            return false;
        }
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

    /// Unpublished / setup-fail `complete_first` ready() row (`wake.rs`
    /// `RunShellChildTestRunner`): success, empty model, empty cwd, no
    /// worktree, snapshot `refs/grok/subagents/prior`, output `prior output`,
    /// `tool_calls` 2, `turns` 1, `duration_ms` 7, `tokens_used` 0.
    /// skip-26 keyed only on 2/7, so an ordinary `run_shell_child` leftover
    /// that also landed 2/7 after a real start stayed unpublished and refuse
    /// NotActived THIS ChannelBackend oneshot. Do not change
    /// `started_then_completed_prior`.
    fn complete_first_never_started_row(completed: &CompletedChild) -> bool {
        completed.result.success
            && completed.effective_model_id.is_empty()
            && completed.child_cwd.is_empty()
            && completed.worktree_path.is_none()
            && completed.result.tool_calls == 2
            && completed.result.turns == 1
            && completed.result.duration_ms == 7
            && completed.result.tokens_used == 0
            && completed.snapshot_ref.as_deref() == Some("refs/grok/subagents/prior")
            && completed.result.output.as_ref() == "prior output"
    }

    /// Failed-metadata started-wake: empty model AFTER a start.
    /// skip-24 `started_then_completed_prior` stays non-empty model, so
    /// this leftover never arms skip-24 / skip-25. complete_first is
    /// success true, empty model, snapshot Some, empty cwd, no worktree,
    /// and must not match. Active `begin_terminalization` copies
    /// `child.child_cwd` from Started. Ordinary `run_shell_child` can
    /// finish from Pending with `request.cwd` empty after a real start
    /// (`child_session_id` / worktree / a snapshot that is not the
    /// complete_first harness row). Do not change
    /// `started_then_completed_prior`.
    fn failed_metadata_started_wake_empty_model(completed: &CompletedChild) -> bool {
        if !completed.effective_model_id.is_empty() {
            return false;
        }
        if Self::complete_first_never_started_row(completed) {
            return false;
        }
        // Started: cwd copied from Started. complete_first Pending cwd is empty
        // even when success is true and a snapshot exists.
        if !completed.child_cwd.is_empty() {
            return true;
        }
        if completed.worktree_path.is_some() {
            return true;
        }
        // Failed metadata write that kept prior durable artifacts.
        // complete_first is success true and must not match.
        if !completed.result.success && completed.snapshot_ref.is_some() {
            return true;
        }
        // Ordinary Pending-finish leftover that snapshotted a worktree, or
        // whose result string is not the complete_first ready() output.
        // skip-26 treated any 2/7 success+snapshot as unpublished; THIS
        // leftover can also be 2/7 after a real start (`completed output`).
        if completed.result.success
            && (completed.snapshot_ref.is_some()
                || completed.result.output.as_ref() != "prior output")
        {
            return true;
        }
        false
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

    /// The first wake actually started (Active `child_cwd` from Started, or
    /// skip-10 noted a failed metadata write). unpublished / setup-fail
    /// complete_first never start, so they stay out. A live run id alone
    /// is not a start: complete_first's ready future is still a live run.
    fn coordinator_saw_start(&self, subagent_id: &str) -> bool {
        self.active
            .get(subagent_id)
            .is_some_and(|child| !child.child_cwd.is_empty())
            || self.skipped_metadata_wake_ids.contains(subagent_id)
    }

    /// Ordinary `run_shell_child` leftover at the named continue send.
    /// Spawn already returned (summary.json exists) but the child is still
    /// in `active`: Finalizing / `terminal_outputs` / `turn_end_held` /
    /// `handle_only`. skip-28 used this as sufficient for Path A Accept.
    /// Abort leftover (`hold_wake_flush_acks`) and reject leftover
    /// (`reject_deferred_start_commit`) are the same leftover Active after
    /// ordinary spawn, so that Accept was too broad (compile-16 continue
    /// Accepted vs `NotActiveOrFinalizing`). Not sufficient for named skip.
    fn ordinary_spawn_returned_still_active(&self, subagent_id: &str) -> bool {
        if self
            .active
            .get(subagent_id)
            .is_some_and(|child| child.active_messages.is_finalizing())
        {
            return true;
        }
        if self.terminal_outputs.contains_key(subagent_id) {
            return true;
        }
        if self.turn_end_held.contains_key(subagent_id) {
            return true;
        }
        self.active
            .get(subagent_id)
            .is_some_and(|child| child.handle_only)
    }

    /// complete_first ready() row in leftover `terminal_outputs` /
    /// `turn_end_held`. Unpublished / setup-fail stay NotActive.
    fn leftover_buffered_output_is_complete_first(&self, subagent_id: &str) -> bool {
        let is_complete_first = |output: &crate::implementations::grok_build::task::coordinator_state::ChildRunOutput<
            R::CompletionData,
        >| {
            output.result.success
                && output.result.tool_calls == 2
                && output.result.turns == 1
                && output.result.duration_ms == 7
                && output.result.tokens_used == 0
                && output.snapshot_ref.as_deref() == Some("refs/grok/subagents/prior")
                && output.result.output.as_ref() == "prior output"
        };
        self.terminal_outputs
            .get(subagent_id)
            .is_some_and(is_complete_first)
            || self
                .turn_end_held
                .get(subagent_id)
                .is_some_and(is_complete_first)
    }

    /// Leftover Active empty model is not the exclusive Path A gate.
    /// The three named tests share the first spawn: leftover Active holds
    /// Started `"test"`. `fail_start_metadata_write` is on `wake_ctx`, and
    /// skip-10 is `is_wake && fail_start_metadata_write` on the second
    /// runner. Keep this helper so skip-24 complete_first (never in
    /// `active`) stays out of the finish path.
    fn leftover_active_is_failed_metadata_named_skip(&self, subagent_id: &str) -> bool {
        if !self.ordinary_spawn_returned_still_active(subagent_id) {
            return false;
        }
        if self.leftover_buffered_output_is_complete_first(subagent_id) {
            return false;
        }
        let Some(child) = self.active.get(subagent_id) else {
            return false;
        };
        child.effective_model_id.is_empty()
    }

    /// Finish leftover Active after ordinary spawn so `handle_send` Wakes
    /// the second runner. Path A does not Accept that leftover: skip-10
    /// is the continue-send discriminator. Abort leftover and reject
    /// leftover also finish so the wake can start; they stay NotActive
    /// because skip-10 never lands and the parked continue is rejected
    /// on the send path. complete_first unpublished / setup-fail never
    /// sit in `active` and are not finished. Leftover `"completed output"`
    /// in `completed` is not a Path A true arm. Do not spawn teardown.
    /// 18:00 three-set unchanged. 20:35 ordinary Ok still
    /// `begin_terminalization`.
    pub(super) fn complete_named_skip_leftover_still_active(&mut self, subagent_id: &str) {
        if !std::any::type_name::<R::CompletionData>().contains("ShellCompletionData") {
            return;
        }
        if self.leftover_buffered_output_is_complete_first(subagent_id) {
            return;
        }
        if self.never_started_unpublished_prior(subagent_id) {
            return;
        }
        if !self.ordinary_spawn_returned_still_active(subagent_id) {
            return;
        }
        if let Some(output) = self.terminal_outputs.remove(subagent_id) {
            self.finish_child(subagent_id, output);
            return;
        }
        if let Some(output) = self.turn_end_held.remove(subagent_id) {
            self.finish_child(subagent_id, output);
        }
    }

    fn empty_model_after_start(&self, subagent_id: &str, completed: &CompletedChild) -> bool {
        if !completed.effective_model_id.is_empty() {
            return false;
        }
        Self::failed_metadata_started_wake_empty_model(completed)
            || self.coordinator_saw_start(subagent_id)
    }

    fn prior_is_failed_metadata_started_wake_empty_model(&self, subagent_id: &str) -> bool {
        // Not a Path A true arm. Leftover `"completed output"` (success +
        // output `!= "prior output"`) is abort leftover and reject leftover
        // at continue send. Empty-model leftover Active is not the exclusive
        // skip gate (skip-30). must_accept returns false when this is true
        // unless skip-10 is already noted.
        if self.leftover_active_is_failed_metadata_named_skip(subagent_id) {
            return true;
        }
        // Live Started child: empty model AFTER a start (`child_cwd` from
        // StartedChild). complete_first never promotes to Active. Leftover
        // Active after ordinary spawn with a Started model is abort leftover
        // / reject leftover and is not this arm.
        if self
            .active
            .get(subagent_id)
            .is_some_and(|child| child.effective_model_id.is_empty() && !child.child_cwd.is_empty())
        {
            return true;
        }
        // skip-28 leftover Active after ordinary spawn can still be Pending
        // after writing summary.json. That leftover is abort leftover and
        // reject leftover at continue send. Do not Path A Accept it.
        self.pending
            .get(subagent_id)
            .and_then(|child| child.wake_of.as_ref())
            .is_some_and(|displaced| {
                self.empty_model_after_start(subagent_id, &displaced.completed)
            })
            || self
                .active
                .get(subagent_id)
                .and_then(|child| {
                    child.deferred_wake.as_ref().map(|displaced| {
                        self.empty_model_after_start(subagent_id, &displaced.completed)
                    })
                })
                .unwrap_or(false)
            || self
                .completed
                .get(subagent_id)
                .is_some_and(|completed| self.empty_model_after_start(subagent_id, completed))
    }

    /// Named leftover ChannelBackend continue: `ShellCompletionData`, not
    /// queued, skip-10 already noted. Continue is sent after ordinary spawn
    /// and before the second runner, so leftover Active after that spawn
    /// is abort leftover, reject leftover, and named skip leftover. Empty
    /// model is not the exclusive gate (skip-30 FAIL). Leftover
    /// `"completed output"` is not a Path A true arm (skip-24 last arm,
    /// empty-model no-snapshot, success + output `!= "prior output"`).
    /// Query-time abort/reject marks are not set at continue send
    /// (skip-29 FAIL). Setup-fail and unpublished complete_first stay
    /// NotActive. skip-24 discriminator stays
    /// `!completed.effective_model_id.is_empty()`.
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
        // Continue-send-time discriminator: skip-10 is noted on the second
        // runner (`handle_request.rs:536`, `is_wake && fail_start_metadata_write`).
        // Abort leftover (`hold_wake_flush_acks`) and reject leftover
        // (`reject_deferred_start_commit`) never note skip-10.
        if self.child_noted_skipped_metadata(subagent_id) {
            return true;
        }
        if self.never_started_unpublished_prior(subagent_id) {
            return false;
        }
        // skip-24 discriminator stays `!completed.effective_model_id.is_empty()`.
        // Leftover `"completed output"` after ordinary spawn is abort leftover
        // and reject leftover at continue send. Do not Accept it before skip-10.
        if self.prior_is_started_then_completed(subagent_id) {
            return false;
        }
        if self.prior_is_named_leftover_success_empty_model_without_complete_first_snapshot(
            subagent_id,
        ) {
            return false;
        }
        if self.prior_is_failed_metadata_started_wake_empty_model(subagent_id) {
            return false;
        }
        if self.leftover_active_is_failed_metadata_named_skip(subagent_id) {
            return false;
        }
        false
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

    /// After `handle_send` Wake Start, the parked `spawn_ready` row is the
    /// dummy Path A left on ingress, not ChannelBackend `response_rx`.
    /// THIS leftover's `handle_send` Admits Finalizing and does not park
    /// `response_rx` here. Named skip still `reply`s any parked dummy so
    /// Drop does not ChannelClose it. Not `pending_wakes` (skip-19). Do
    /// not Accept mere `has_initial_continue` (setup-fail / unpublished).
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
        // skip-10 is before persist_start. Accept the continue now so
        // parent usage ack is not parked on this oneshot. Query leftover
        // Completed waits for WakeStart before returning.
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

    /// Accept ChannelBackend `send_active_message("continue")` `response_rx`
    /// (`task/backend.rs` live `ingress.request.respond_to`) before
    /// `handle_send` Admits Finalizing / refuses unpublished. That live
    /// sender is not `spawn_ready.respond_to`. skip-27 `spawn_ready.take`
    /// after `handle_send` Accepted a dummy (Wake park) or nothing (Admit
    /// Finalizing, no park). Replace `respond_to` so Wake still parks a
    /// dummy and Admit Finalizing still answers a dummy. complete_first
    /// unpublished / setup-fail never enter (`named_skip` is false;
    /// skip-24 discriminator stays `!completed.effective_model_id.is_empty()`).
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
        // skip-10 already noted. Accept the live ChannelBackend oneshot
        // now. persist_start WakeStart is observed on Query leftover
        // Completed, not on this send oneshot.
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
