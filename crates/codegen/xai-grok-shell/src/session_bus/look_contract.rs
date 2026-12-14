//! Frozen look / subagents descendant and background-command rows.

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DescendantRow {
    pub id: String,        // child session id
    pub layer: String,     // "L2" or "L3"
    pub parent: String,    // parent session id
    pub state: String,     // thinking | tool_running | children_running | idle
    pub tool: String,      // current tool title, empty when none
    pub elapsed_secs: u64, // whole seconds since the child started
}

pub fn normalize_look_state(raw: &str) -> &str {
    match raw.trim() {
        "thinking" | "tool_running" | "plan_ready" | "children_running" => raw.trim(),
        _ => "idle",
    }
}

pub fn descendant_layer(depth: Option<u32>) -> &'static str {
    if depth.is_some_and(|d| d >= 2) {
        "L3"
    } else {
        "L2"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BgCommandRow {
    pub owner: String,     // session id of the L1 or descendant that owns the command
    pub command: String,   // BgTaskState.description if Some, else BgTaskState.command
    pub elapsed_secs: u64, // whole seconds since BgTaskState.start_time
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubagentsSnapshot {
    pub descendants: Vec<DescendantRow>,
    pub bg_commands: Vec<BgCommandRow>,
}
