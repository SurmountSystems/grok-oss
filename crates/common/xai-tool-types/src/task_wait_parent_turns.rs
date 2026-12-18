//! GitHub issue 291: waiting on a child costs the parent no progress turns.
//!
//! The wait-tool copy currently prefers `timeout_ms` 0 snapshots, which teaches
//! a poll loop. Waiting is one blocking call that returns once.

use super::*;

fn wait_tool_naming() -> TaskOutputToolNaming<'static> {
    TaskOutputToolNaming {
        monitor_tool: Some("monitor"),
        read_tool: Some("read_file"),
        bash_background_param: Some("background"),
        bash_block_param: None,
        subagent_background_param: Some("background"),
        task_ids_param: "task_ids",
        timeout_ms_param: "timeout_ms",
        task_id_param: "task_id",
    }
}

fn schema_field_description(schema: &serde_json::Value, field: &str) -> String {
    schema
        .pointer(&format!("/properties/{field}/description"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("missing {field} description: {schema}"))
        .to_owned()
}

fn assert_waiting_adds_no_progress_turns(copy: &str, label: &str) {
    let lower = copy.to_ascii_lowercase();
    assert!(
        lower.contains("one blocking") && lower.contains("returns once"),
        "{label}: waiting is one blocking call that returns once: {copy}"
    );
    assert!(
        lower.contains("do not poll"),
        "{label}: must not teach a poll loop: {copy}"
    );
    assert!(
        lower.contains("progress turn") || lower.contains("progress narration"),
        "{label}: must not inject progress narration as extra parent turns: {copy}"
    );
    assert!(
        !lower.contains("the default for a long-running builder"),
        "{label}: wait-tool must not prefer timeout_ms 0 snapshots as the wait: {copy}"
    );
    assert!(
        !lower.contains("do not start a blocking wait"),
        "{label}: must not forbid the blocking wait: {copy}"
    );
    assert!(
        !lower.contains("do not use a blocking wait as the default"),
        "{label}: wait-tool must not prefer snapshots over a blocking wait: {copy}"
    );
}

/// Issue 291. Waiting is one blocking call that returns once. Snapshots do not
/// add progress turns. The wait-tool description currently prefers
/// `timeout_ms` 0 snapshots.
#[test]
fn waiting_on_a_subagent_adds_no_progress_turns_to_the_parent() {
    let wait_desc = build_task_output_description(&wait_tool_naming());
    let wait_tasks = build_wait_tasks_description(&WaitTasksToolNaming {
        background_retrieval_tool: "get_task_output",
        bash_background_param: Some("background"),
        bash_block_param: None,
        subagent_background_param: Some("background"),
    });
    let schema = serde_json::to_value(schemars::schema_for!(TaskOutputToolInput)).unwrap();
    let task_ids = schema_field_description(&schema, "task_ids");
    let timeout_ms = schema_field_description(&schema, "timeout_ms");
    let spawn_notice = format_subagent_started_background(
        "sa-wait",
        "explore",
        &BackgroundNoticeNaming::CANONICAL,
        false,
    );

    assert_waiting_adds_no_progress_turns(&wait_desc, "get_task_output description");
    assert_waiting_adds_no_progress_turns(&wait_tasks, "wait_tasks description");
    assert_waiting_adds_no_progress_turns(&task_ids, "TaskOutputToolInput.task_ids");
    assert_waiting_adds_no_progress_turns(&timeout_ms, "TaskOutputToolInput.timeout_ms");
    assert_waiting_adds_no_progress_turns(&spawn_notice, "background spawn notice");
}
