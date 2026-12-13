//! Occupancy persist/restore drop for unique-while-live reserved descriptions.
//!
//! Exact strings match pager Goal Done stop
//! (`crate::app::acp_handler::goal_role_stop`): `goal achievement skeptic`
//! and `goal summarizer`. Do not keep a completed reserved-description row
//! as live uniqueness occupancy.

use super::SubagentInfo;
use serde::Deserialize;
use std::path::Path;

/// Exact reserved descriptions uniqueness occupancy must not keep after finish.
fn is_reserved_live_occupancy_description(description: &str) -> bool {
    description == "goal achievement skeptic" || description == "goal summarizer"
}

/// Persist still-running occupancy only. A completed reserved-description
/// row is not written even if in-memory still looks live.
pub(crate) fn nested_occupancy_row_should_persist(
    info: &SubagentInfo,
    parent_cwd: &Path,
    parent_session_id: &str,
) -> bool {
    if !info.is_running() {
        return false;
    }
    !reserved_description_occupancy_is_completed(info, parent_cwd, parent_session_id)
}

/// A reserved-description occupancy row whose host already finished.
/// Generic non-reserved occupancy is never completed by this helper.
pub(crate) fn reserved_description_occupancy_is_completed(
    info: &SubagentInfo,
    parent_cwd: &Path,
    parent_session_id: &str,
) -> bool {
    if !is_reserved_live_occupancy_description(info.description.as_ref()) {
        return false;
    }
    if !info.is_running() || info.has_terminal_host_status() {
        return true;
    }
    nested_host_exited_on_disk(info, parent_cwd, parent_session_id)
        || nested_output_is_not_refuted(info, parent_cwd, parent_session_id)
}

fn nested_subagent_dir(
    parent_cwd: &Path,
    parent_session_id: &str,
    subagent_id: &str,
) -> std::path::PathBuf {
    super::effective_grok_home()
        .join("sessions")
        .join(urlencoding::encode(&parent_cwd.to_string_lossy()).as_ref())
        .join(parent_session_id)
        .join("subagents")
        .join(subagent_id)
}

fn nested_host_exited_on_disk(
    info: &SubagentInfo,
    parent_cwd: &Path,
    parent_session_id: &str,
) -> bool {
    let meta_path = nested_subagent_dir(parent_cwd, parent_session_id, info.subagent_id.as_ref())
        .join("meta.json");
    let Ok(content) = std::fs::read_to_string(&meta_path) else {
        return false;
    };
    let Ok(meta) = serde_json::from_str::<super::SubagentMetaSlice>(&content) else {
        return false;
    };
    super::meta_status_is_host_exit(&meta.status)
}

#[derive(Debug, Deserialize)]
struct SubagentOutputSlice {
    #[serde(default)]
    output: Option<String>,
}

fn nested_output_is_not_refuted(
    info: &SubagentInfo,
    parent_cwd: &Path,
    parent_session_id: &str,
) -> bool {
    let output_path = nested_subagent_dir(parent_cwd, parent_session_id, info.subagent_id.as_ref())
        .join("output.json");
    let Ok(content) = std::fs::read_to_string(&output_path) else {
        return false;
    };
    let Ok(slice) = serde_json::from_str::<SubagentOutputSlice>(&content) else {
        return false;
    };
    slice
        .output
        .as_deref()
        .is_some_and(|output| output.trim() == "Not Refuted")
}
