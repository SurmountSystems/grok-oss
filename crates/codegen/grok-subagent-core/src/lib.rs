//! ACP-free 0016 subagent hierarchy policy, capability intersection, role and
//! persona config types, resume identity validation, L1/L2/L3 harness helpers,
//! and fail-fast per-path write lock.

#![deny(clippy::indexing_slicing)]

pub mod config;
pub mod harness;
pub mod hierarchy;
pub mod resume;
pub mod write_lock;

pub use config::{PersonaIOField, SubagentPersona, SubagentRole};
pub use harness::{
    AgentLayer, EARLY_L2_EXIT_WINDOW_SECS, EARLY_L2_FEW_TOOL_CALLS, HARNESS_FEEDBACK_FILE,
    HarnessFailure, HarnessFeedback, L1ResumeRow, L2ExitAction, LIVE_CHECK_REMOTE_RESOURCE,
    SOFT_MESSAGES_FILE, SoftMessage, append_harness_feedback, append_soft_message, early_l2_exit,
    harness_feedback_path, is_done, is_spawn_duplicate, l2_exit_action, other_live_l1_session_ids,
    post_restart_check_is_allowed, post_restart_help, read_harness_feedback, read_soft_messages,
    record_harness_feedback, resumes_same_l2, soft_messages_path,
};
pub use hierarchy::{
    CHILD_TASK_DESCRIPTION, L1_FAST_PATH_TEXT, MAX_SUBAGENT_DEPTH, SpawnAdmission, SpawnedLayer,
    admit_spawn, intersect_capability_modes, l2_task_omits_l1_fast_path, nested_spawn_allowed,
    spawned_agent_may_spawn,
};
pub use resume::{
    ContextSource, EffectiveRuntimeConfig, ResumeSourceSpec, ResumeValidationError,
    validate_resume_identity_fields, validate_resume_identity_spec,
};
pub use write_lock::{
    PathHeldError, PerPathReadGuard, PerPathWriteGuard, format_soft_assignment_reminder, held,
    normalize_lock_path, published_cow_snapshot, release_holder, try_acquire_read,
    try_acquire_write, try_acquire_writes, try_reserve_writes,
};
