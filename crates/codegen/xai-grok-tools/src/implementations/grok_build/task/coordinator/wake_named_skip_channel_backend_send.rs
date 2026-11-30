//! ChannelBackend continue send: Accept named skip without skip-10.
//!
//! skip-24 took `spawn_ready.respond_to` after `handle_send`. Named leftover
//! ordinary spawn can finish from Pending (`effective_model_id` empty,
//! `snapshot_ref` None). That is not complete_first (empty model *and* a
//! snapshot). skip-24's `started_then_completed_prior` is non-empty model
//! only, so refuse NotActived THIS ChannelBackend oneshot and take was
//! empty. skip-25 armed success empty model without complete_first
//! snapshot. Failed-metadata started-wake still has an empty model AFTER
//! a start (`child_cwd` from Started), so skip-25 never armed. Arm named
//! leftover (non-empty model, success empty model without complete_first
//! snapshot, or empty model after a start), Accept the live
//! `ingress.request.respond_to` (`task/backend.rs` `response_rx`), then
//! `handle_send` still Wakes on a dummy oneshot. complete_first setup-fail
//! / unpublished stay `NotActiveOrFinalizing`. Do not restore skip-8/9/13.
//! Bound stays 45s. Keep 20:35 and 18:00.
//! `started_then_completed_prior` stays `!completed.effective_model_id.is_empty()`.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::active_message::ActiveMessageIngress;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Actor send-path for a ChannelBackend continue. Arm named skip,
    /// Accept the live `ingress.request.respond_to` oneshot, then refuse
    /// unpublished complete_first. Do not skip-10.
    pub(super) fn handle_named_skip_channel_backend_continue_send(
        &mut self,
        id: &str,
        mut ingress: ActiveMessageIngress,
    ) {
        // complete_first is success true with an empty model *and* a
        // snapshot. Do not arm that prior: refuse must still NotActive.
        // Named leftover (non-empty model, success empty model without
        // complete_first snapshot, or empty model after a start) arms so
        // harvest does not treat it as setup-fail, and Accepts the live
        // ChannelBackend oneshot *before* unpublished refuse can answer it.
        let named_skip = self.named_skip_channel_backend_continue_must_accept(id);
        if named_skip {
            self.arm_named_skip_channel_backend_continue(id);
            // skip-24 took `spawn_ready` after `handle_send`. Empty-model
            // Pending finish was unpublished, so refuse answered first and
            // take was empty. THIS leftover's `response_rx` is the live
            // `ingress.request.respond_to`. Accept it before refuse.
            // Dummy `respond_to` still lets Wake start. complete_first is
            // not named_skip (empty model *and* snapshot).
            self.accept_named_skip_channel_backend_continue_oneshot(&mut ingress);
        }
        let Some(ingress) = self.refuse_unpublished_continue_before_send(id, ingress) else {
            return;
        };
        self.handle_send_active_message(ingress);
        // ChannelBackend `send_active_message("continue")` parks `respond_to`
        // in `spawn_ready`. Take that sender and `reply(Accepted)` before
        // setup-fail harvest can `NotActiveOrFinalizing` the named leftover
        // oneshot (`pending.wake_of` without skip-10). Named wait is
        // `task/backend.rs` `response_rx.await`. Do not skip-10. Do not arm
        // or Accept complete_first (success true, empty model): refuse
        // NotActives unpublished, harvest NotActives setup-fail.
        if named_skip {
            self.arm_named_skip_channel_backend_continue(id);
        }
        self.answer_channel_backend_continue_after_send(id);
        self.admit_continue_unless_queued_at_concurrent_limit(id);
        self.refuse_setup_failure_continue_before_observer(id);
    }
}
