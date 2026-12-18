//! GitHub issue 291: waiting on a child costs the parent no progress turns.
//!
//! Compaction reminders currently tell the model to poll with
//! `timeout_ms` 0 snapshots. Waiting is one blocking call that returns once.

use super::*;

fn tools_renamed() -> SubagentToolNames<'static> {
    SubagentToolNames {
        poll: "get_command_or_subagent_output",
        cancel: "kill_command_or_subagent",
    }
}

fn running_child() -> RunningSubagent<'static> {
    RunningSubagent {
        subagent_id: "sa-wait",
        subagent_type: Some("explore"),
        description: Some("explore"),
        elapsed_secs: 12,
    }
}

/// Issue 291. After compact, a still-running child must not be polled. Waiting
/// is one blocking call that returns once. Snapshots do not add progress turns.
#[test]
fn waiting_on_a_subagent_adds_no_progress_turns_to_the_parent() {
    let agents = [running_child()];
    let state = ActiveAgentReminderState {
        running_subagents: &agents,
        ..Default::default()
    };
    let out = format_active_agent_reminder(&state, Some(&tools_renamed())).expect("reminder");
    let lower = out.to_ascii_lowercase();
    assert!(
        out.contains("get_command_or_subagent_output"),
        "reminder must name the wait tool: {out}"
    );
    assert!(
        lower.contains("one blocking") && lower.contains("returns once"),
        "waiting is one blocking call that returns once: {out}"
    );
    assert!(
        lower.contains("do not poll"),
        "compaction reminder must not teach a poll loop: {out}"
    );
    assert!(
        lower.contains("progress turn") || lower.contains("progress narration"),
        "compaction reminder must not inject progress narration as extra parent turns: {out}"
    );
    assert!(
        !lower.contains("omit timeout or pass 0"),
        "compaction reminder must not prefer timeout_ms 0 snapshots: {out}"
    );
    assert!(
        !lower.contains("do not start a blocking wait"),
        "compaction reminder must not forbid the blocking wait: {out}"
    );
    assert!(
        !lower.contains("optional snapshot"),
        "compaction reminder must not tell the model to poll: {out}"
    );
}
