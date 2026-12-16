//! Frozen look / subagents descendant and background-command rows.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One nested L2 or L3 row. Product JSON/TOON names the seconds field `elapsed`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DescendantRow {
    pub id: String,     // child session id
    pub layer: String,  // "L2" or "L3"
    pub parent: String, // parent session id
    pub state: String,  // thinking | tool_running | children_running | idle
    pub tool: String,   // current tool title, empty when none
    #[serde(rename = "elapsed")]
    pub elapsed_secs: u64, // whole seconds since the child started
    /// Whole seconds this descendant has been in `state`.
    #[serde(default)]
    pub state_secs: u64,
    /// Whole seconds since the last tool call. Absent when this child has never called a tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs_since_tool_call: Option<u64>,
    /// Latest visible line, capped at 120 characters.
    #[serde(default)]
    pub last_line: String,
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

/// One running background shell command. Product JSON/TOON names the seconds field `elapsed`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BgCommandRow {
    pub owner: String,   // session id of the L1 or descendant that owns the command
    pub command: String, // BgTaskState.description if Some, else BgTaskState.command
    #[serde(rename = "elapsed")]
    pub elapsed_secs: u64, // whole seconds since BgTaskState.start_time
}

/// Depth 0 hides every descendant. Depth 1 is L2. Depth 2 or more is L2 and L3.
pub(crate) fn descendant_visible_at_depth(depth: u32, layer: &str) -> bool {
    match depth {
        0 => false,
        1 => layer == "L2",
        _ => layer == "L2" || layer == "L3",
    }
}

pub(crate) fn filter_descendants_by_depth(
    rows: &[DescendantRow],
    depth: u32,
) -> Vec<DescendantRow> {
    rows.iter()
        .filter(|row| descendant_visible_at_depth(depth, &row.layer))
        .cloned()
        .collect()
}

/// Keep a background row when its owner is the L1, a visible descendant, or
/// not among the snapshot descendants (L1-owned when `session_id` is omitted).
pub(crate) fn filter_bg_commands_for_visible_owners(
    bg_commands: &[BgCommandRow],
    original_descendants: &[DescendantRow],
    visible_descendants: &[DescendantRow],
    session_id: Option<&str>,
) -> Vec<BgCommandRow> {
    bg_commands
        .iter()
        .filter(|row| {
            session_id.is_some_and(|id| row.owner == id)
                || visible_descendants.iter().any(|d| d.id == row.owner)
                || original_descendants.iter().all(|d| d.id != row.owner)
        })
        .cloned()
        .collect()
}

/// Quiet rows are `{id,layer,state}`. Normal and full keep today's six fields.
pub(crate) fn project_descendant_row(row: &DescendantRow, quiet: bool) -> Value {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(row.id.clone()));
    object.insert("layer".to_owned(), Value::String(row.layer.clone()));
    if quiet {
        object.insert("state".to_owned(), Value::String(row.state.clone()));
        return Value::Object(object);
    }
    object.insert("parent".to_owned(), Value::String(row.parent.clone()));
    object.insert("state".to_owned(), Value::String(row.state.clone()));
    object.insert("tool".to_owned(), Value::String(row.tool.clone()));
    object.insert("elapsed".to_owned(), Value::from(row.elapsed_secs));
    object.insert("state_secs".to_owned(), Value::from(row.state_secs));
    if let Some(secs) = row.secs_since_tool_call {
        object.insert("secs_since_tool_call".to_owned(), Value::from(secs));
    }
    let last_line = clip_last_line(&row.last_line);
    if !last_line.is_empty() {
        object.insert("last_line".to_owned(), Value::String(last_line));
    }
    Value::Object(object)
}

/// Nested last-line column. Longer values are cut at 120 characters.
#[must_use]
pub fn clip_last_line(raw: &str) -> String {
    match raw.char_indices().nth(120) {
        Some((idx, _)) => raw[..idx].to_owned(),
        None => raw.to_owned(),
    }
}

/// Background-command rows are `{owner,command,elapsed}` at every verbosity that prints them.
pub(crate) fn project_bg_command_row(row: &BgCommandRow) -> Value {
    let mut object = Map::new();
    object.insert("owner".to_owned(), Value::String(row.owner.clone()));
    object.insert("command".to_owned(), Value::String(row.command.clone()));
    object.insert("elapsed".to_owned(), Value::from(row.elapsed_secs));
    Value::Object(object)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubagentsSnapshot {
    pub descendants: Vec<DescendantRow>,
    pub bg_commands: Vec<BgCommandRow>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bus `descendant_layer` is the same depth rule the UI list uses:
    /// depth 0 / 1 / None is L2 (`is_l2_list_row`), depth 2 or more is L3.
    #[test]
    fn bus_subagents_layer_matches_ui_layer() {
        assert_eq!(descendant_layer(None), "L2");
        assert_eq!(descendant_layer(Some(0)), "L2");
        assert_eq!(descendant_layer(Some(1)), "L2");
        assert_eq!(descendant_layer(Some(2)), "L3");
        assert_eq!(descendant_layer(Some(3)), "L3");

        let l2 = DescendantRow {
            id: "sess-l2".to_owned(),
            layer: descendant_layer(Some(1)).to_string(),
            parent: "sess-l1".to_owned(),
            ..Default::default()
        };
        let l3 = DescendantRow {
            id: "sess-l3".to_owned(),
            layer: descendant_layer(Some(2)).to_string(),
            parent: "sess-l2".to_owned(),
            ..Default::default()
        };

        assert_eq!(l2.layer, "L2");
        assert_eq!(l3.layer, "L3");
        assert_ne!(l2.layer, l3.layer);
        assert!(descendant_visible_at_depth(1, &l2.layer));
        assert!(
            !descendant_visible_at_depth(1, &l3.layer),
            "depth-1 look must hide L3 the same way the L1 UI list hides depth-2 rows"
        );
        assert!(descendant_visible_at_depth(2, &l2.layer));
        assert!(descendant_visible_at_depth(2, &l3.layer));
        let visible = filter_descendants_by_depth(&[l2.clone(), l3.clone()], 1);
        assert_eq!(
            visible
                .iter()
                .map(|row| row.layer.as_str())
                .collect::<Vec<_>>(),
            vec!["L2"],
            "bus look depth 1 must match the L1 UI list: L2 only, not L3"
        );
    }
}
