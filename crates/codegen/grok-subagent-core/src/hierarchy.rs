//! Pure 0016 subagent layer hierarchy, depth admission, and capability intersection.

use xai_tool_types::SubagentCapabilityMode;

/// Unset nesting ceiling: L1 spawns L2, L2 spawns L3, and L3 never spawns L4.
pub const MAX_SUBAGENT_DEPTH: u32 = 2;

/// L1 only. One already-named host command, one already-named path read,
/// one asked-for report quote, one already-named one-line edit.
pub const L1_FAST_PATH_TEXT: &str = "one already-named host command, one already-named path read, one asked-for report quote, one already-named one-line edit";

/// Instruction text attached when L1 spawns an L2 coordinator.
pub const CHILD_TASK_DESCRIPTION: &str = "\
The L2 records spawn, wait, read_l3_report, write_l2_report. The L2 does not grep, edit, or review. \
Launch a specialist (L3) for an independent sub-task.\n\
\n\
An L2 coordinator for implement work must spawn L3 for greps, reads, and product edits. \
L2 does not fill 200k implementing. Compact on that L2 is a product miss when the cause is L2-solo implement tools. \
L2 may compact (ordinary AUTO compact still fires at 95% of nested 200k). \
L3 must not compact-and-continue. No L4. \
Give each L3 a distinct description. One reviewer unless the Operator asked for more. \
Token Economy effort is not reviewer count.\n\
\n\
Usage: specify a short ${{ params.task.description }} and a detailed ${{ params.task.prompt }}.\n\
${{ params.task.run_in_background }}: Returns immediately with a subagent_id.";

/// True when `task` does not carry [`L1_FAST_PATH_TEXT`].
pub fn l2_task_omits_l1_fast_path(task: &str) -> bool {
    !task.contains(L1_FAST_PATH_TEXT)
        && !task.contains("one already-named host command")
        && !task.contains("one already-named path read")
        && !task.contains("one asked-for report quote")
        && !task.contains("one already-named one-line edit")
}

/// Layer of an admitted child. L1 is the main session and is never spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnedLayer {
    /// Depth-1 coordinator. Only L1 (parent depth 0) creates this layer.
    L2Coordinator,
    /// Specialist. An L2 spawn is this layer, and it cannot spawn.
    L3Specialist,
}

/// Whether a spawn from this parent depth is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnAdmission {
    /// The child stays within `max_depth`.
    Allow {
        layer: SpawnedLayer,
        /// The child may itself call spawn_subagent.
        may_spawn: bool,
    },
    /// The child would be deeper than `max_depth`.
    RejectDepthLimit,
}

/// The agent at `depth` may call spawn_subagent.
///
/// Depth 0 is L1 and depth 1 is an L2 coordinator. Both may spawn while
/// `depth < max_depth`. Depth 2 and beyond is an L3 specialist and must
/// not spawn, even when a higher numeric ceiling would still have room.
pub fn nested_spawn_allowed(depth: u32, max_depth: u32) -> bool {
    depth < max_depth && depth < 2
}

/// The child may itself spawn only when L1 admits an L2 still under the ceiling.
pub fn spawned_agent_may_spawn(parent_depth: u32, child_depth: u32, max_depth: u32) -> bool {
    parent_depth == 0 && nested_spawn_allowed(child_depth, max_depth)
}

/// Admit a spawn from `parent_depth` under `max_depth`.
///
/// Only L1 spawns an L2 coordinator. Any deeper spawner admits an L3
/// specialist that cannot spawn. A child deeper than `max_depth` is rejected.
pub fn admit_spawn(parent_depth: u32, max_depth: u32) -> SpawnAdmission {
    let child_depth = parent_depth.saturating_add(1);
    if child_depth > max_depth {
        return SpawnAdmission::RejectDepthLimit;
    }
    let may_spawn = spawned_agent_may_spawn(parent_depth, child_depth, max_depth);
    if parent_depth == 0 {
        SpawnAdmission::Allow {
            layer: SpawnedLayer::L2Coordinator,
            may_spawn,
        }
    } else {
        SpawnAdmission::Allow {
            layer: SpawnedLayer::L3Specialist,
            may_spawn,
        }
    }
}

/// Narrow requested capability mode against an optional ceiling.
pub fn intersect_capability_modes(
    requested: Option<SubagentCapabilityMode>,
    ceiling: Option<SubagentCapabilityMode>,
) -> Option<SubagentCapabilityMode> {
    use SubagentCapabilityMode as Mode;
    match (requested, ceiling) {
        (None, None) => None,
        (Some(mode), None) | (None, Some(mode)) => Some(mode),
        (Some(Mode::All), Some(mode)) | (Some(mode), Some(Mode::All)) => Some(mode),
        (Some(Mode::ReadOnly), Some(_)) | (Some(_), Some(Mode::ReadOnly)) => Some(Mode::ReadOnly),
        (Some(Mode::ReadWrite), Some(Mode::ReadWrite)) => Some(Mode::ReadWrite),
        (Some(Mode::Execute), Some(Mode::Execute)) => Some(Mode::Execute),
        (Some(Mode::ReadWrite), Some(Mode::Execute))
        | (Some(Mode::Execute), Some(Mode::ReadWrite)) => Some(Mode::ReadOnly),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_admission_enforces_l1_l2_l3_and_blocks_l4() {
        assert_eq!(MAX_SUBAGENT_DEPTH, 2);
        assert_eq!(
            admit_spawn(0, MAX_SUBAGENT_DEPTH),
            SpawnAdmission::Allow {
                layer: SpawnedLayer::L2Coordinator,
                may_spawn: true,
            }
        );
        assert_eq!(
            admit_spawn(1, MAX_SUBAGENT_DEPTH),
            SpawnAdmission::Allow {
                layer: SpawnedLayer::L3Specialist,
                may_spawn: false,
            }
        );
        assert_eq!(
            admit_spawn(2, MAX_SUBAGENT_DEPTH),
            SpawnAdmission::RejectDepthLimit
        );
        assert!(!nested_spawn_allowed(2, 10));
        assert!(!spawned_agent_may_spawn(1, 1, 2));
        assert!(l2_task_omits_l1_fast_path(CHILD_TASK_DESCRIPTION));
        assert!(!l2_task_omits_l1_fast_path(L1_FAST_PATH_TEXT));
    }

    #[test]
    fn capability_intersection_narrows_strictly() {
        assert_eq!(
            intersect_capability_modes(
                Some(SubagentCapabilityMode::ReadWrite),
                Some(SubagentCapabilityMode::Execute)
            ),
            Some(SubagentCapabilityMode::ReadOnly)
        );
        assert_eq!(
            intersect_capability_modes(
                Some(SubagentCapabilityMode::All),
                Some(SubagentCapabilityMode::ReadOnly)
            ),
            Some(SubagentCapabilityMode::ReadOnly)
        );
    }
}
