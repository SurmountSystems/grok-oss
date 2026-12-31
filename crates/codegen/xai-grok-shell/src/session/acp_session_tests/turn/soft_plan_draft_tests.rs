//! Isolated Preview drafting refuses write, edit, and shell tool calls.

use super::soft_plan_draft::refuse_write_edit_or_shell_during_soft_plan_draft;

#[test]
fn soft_plan_draft_refuses_a_write_tool_call() {
    let identity = Some("add-feature-01ARZ3NDEKTSV4RRFFQ69G5FAV.md");
    assert!(
        refuse_write_edit_or_shell_during_soft_plan_draft(identity, "write"),
        "Isolated Preview drafting must not run a write tool",
    );
    for name in ["edit", "str_replace", "search_replace", "bash", "shell"] {
        assert!(
            refuse_write_edit_or_shell_during_soft_plan_draft(identity, name),
            "Isolated Preview drafting must not run {name}",
        );
    }
    assert!(
        !refuse_write_edit_or_shell_during_soft_plan_draft(identity, "read"),
        "read-only tools stay allowed during Isolated Preview drafting",
    );
    assert!(
        !refuse_write_edit_or_shell_during_soft_plan_draft(None, "write"),
        "a write tool still runs when Isolated Preview is not drafting",
    );
}
