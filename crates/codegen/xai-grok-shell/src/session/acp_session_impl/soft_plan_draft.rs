//! Isolated Preview drafting: refuse write, edit, and shell tool calls.

/// Returns true when Isolated Preview is drafting and this tool must not run.
///
/// Write, edit, and shell tools mutate the tree. Isolated Preview drafting
/// must not land those mutations. Read-only tools stay allowed.
pub(crate) fn refuse_write_edit_or_shell_during_soft_plan_draft(
    soft_plan_identity: Option<&str>,
    tool_name: &str,
) -> bool {
    if soft_plan_identity.is_none() {
        return false;
    }
    matches!(
        tool_name,
        "write" | "edit" | "str_replace" | "search_replace" | "bash" | "shell"
    )
}
