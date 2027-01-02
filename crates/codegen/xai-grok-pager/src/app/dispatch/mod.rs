//! Synchronous state dispatch.
//! It takes an [`Action`](crate::app::actions::Action), mutates application state, and returns [`Effect`](crate::app::actions::Effect)s.
//!
//! **Invariants:**
//! - This module never touches the terminal, network, or filesystem.
//! - All mutations are synchronous and deterministic.
//! - Async work is described as [`Effect`](crate::app::actions::Effect) values, not executed.
//! - This makes dispatch fully testable without tokio or a terminal.
//!
//! Imports in this tree use at most one `super::` hop (absolute `crate::` paths otherwise); tests/ shares a fixture prelude via `use super::*;`.
mod auth;
mod billing;
#[cfg(test)]
mod completed_reserved_description_occupancy;
mod cta;
mod ctx;
mod dashboard;
mod dashboard_telemetry;
pub(crate) mod external_editor;
mod global_pause;
mod import_claude;
mod inline_feedback;
mod interject;
mod jump;
mod metadata;
mod modes;
pub(crate) mod notes;
mod permissions;
mod prompt;
mod prompt_ack;
mod queue;
pub(crate) mod rebuild;
#[cfg(test)]
mod rebuild_wal_already_issued;
#[cfg(test)]
mod resume_approved_plan;
mod rewind;
mod router;
mod running;
mod session;
mod settings;
mod soft_stop;
#[cfg(test)]
mod stale_queue_occupancy;
mod start;
mod status;
mod task_result;
mod transcript;
mod turn;
pub(crate) mod unstick;
mod voice;
pub(crate) use auth::retry_nested_resume_after_missing_auth;
pub(crate) use auth::scrollback_has_reauth_prompt;
pub(crate) use auth::scrollback_has_recent_disk_full;
pub(in crate::app) use auth::scrollback_has_recent_error_banner;
pub(crate) use auth::{is_resuming_nested_work_copy, strip_resuming_nested_work_copy};
pub(crate) use billing::{
    CREDIT_LIMIT_RETRY_OPTION_ID, UPSELL_URL_PAYG, UPSELL_URL_UPGRADE,
    background_billing_poll_fetch_billing, background_billing_poll_snapshot_mode,
    is_credit_limit_error,
};
pub(crate) use ctx::sync_sleep_inhibitor;
#[cfg(test)]
pub(crate) use ctx::{SwitchCause, switch_to_agent};
pub(crate) use dashboard::{DashboardStopReadiness, dashboard_stop_readiness};
pub(crate) use modes::{downgrade_displayed_auto_if_gated, effective_auto};
pub(crate) use notes::FEEDBACK_QUESTION_LABEL;
pub(crate) use notes::FEEDBACK_TRACE_UPLOAD_TIMEOUT_MS;
pub(crate) use notes::{recap_unavailable_toast, scrollback_has_user_messages};
pub(crate) use permissions::resolve_permission_queue_transition;
pub(crate) use prompt::dispatch_initial_prompt;
pub(in crate::app) use prompt::{
    present_export_copy_tip, show_small_screen_tip, show_ssh_wrap_tip,
};
pub(crate) use prompt_ack::reconcile_overdue_prompt_acks;
pub(super) use queue::{
    apply_turn_start_shim, arm_send_now_and_paint, flush_held_local_queue_into_wait,
    maybe_drain_queue_and_note_peek, note_peek_page_flip, shim_renders_own_user_block,
};
pub(in crate::app) use rewind::find_user_prompt_entry_for_shell_index;
pub(crate) use router::{dispatch, flush_image_notices};
pub(crate) use session::lifecycle::{
    abandon_unused_home_session, finish_session_start_on_response_ready, maybe_create_home_session,
    reveal_home_session,
};
pub(crate) use session::modal::dispatch_sessions_confirm_close;
pub(crate) use settings::ui::refresh_open_settings_modals;
#[cfg(test)]
pub(crate) use settings::ui::{ROLLBACK_NO_ARM_TOAST, build_pager_snapshot};
pub(crate) use status::commit_minimal_update_notice;
#[cfg(test)]
pub(crate) use turn::{CANCEL_RESEND_GRACE, TURN_END_RECONCILE_GRACE};
pub(crate) use turn::{
    maybe_auto_background_l1_blocking_execute, reconcile_overdue_cancels,
    reconcile_overdue_subagent_kills, reconcile_overdue_turn_ends, sweep_stale_pending_kills,
};
#[cfg(test)]
mod tests;
