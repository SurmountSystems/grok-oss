//! Subagent definition discovery and tool-policy resolution, matching the production spawn path.
use crate::config::{SubagentPersona, SubagentRole};
use crate::types::{EffectiveRuntimeConfig, ResolutionError};
use std::collections::HashMap;
use std::path::Path;
use xai_grok_agent::config::{AgentDefinition, IsolationMode};
use xai_grok_agent::plugins::PluginRegistry;
use xai_grok_agent::prompt::context::{PromptAudience, PromptContext};
use xai_grok_tools::implementations::grok_build::task::types::{
    SubagentCapabilityModeExt, SubagentRuntimeOverrides, prune_orphaned_background_task_tools,
};
use xai_grok_tools::registry::types::ToolConfig;
use xai_grok_tools::types::compat::CompatConfig;
use xai_grok_tools::types::template_renderer::TemplateRenderer;
use xai_grok_tools::types::tool::ToolKind;
use xai_tool_types::{SubagentCapabilityMode, SubagentIsolationMode};
/// Inputs that affect definition discovery and spawn permission.
pub struct DefinitionResolutionContext<'a> {
    pub cwd: &'a Path,
    pub plugins: Option<&'a PluginRegistry>,
    pub cli_agents: &'a [AgentDefinition],
    pub toggles: &'a HashMap<String, bool>,
    pub allowed_types: Option<&'a [String]>,
}
/// Inputs for validating a type when only session CLI names are available.
pub struct DefinitionValidationContext<'a> {
    pub cwd: &'a Path,
    pub plugins: Option<&'a PluginRegistry>,
    pub cli_agent_names: &'a [String],
    pub toggles: &'a HashMap<String, bool>,
    pub allowed_types: Option<&'a [String]>,
}
/// Parent/runtime inputs that choose the production child harness flavor.
pub struct HarnessToolsetContext<'a> {
    pub harness_override: Option<&'a str>,
    pub parent_agent_name: Option<&'a str>,
    pub parent_model_agent_type: Option<&'a str>,
    pub file_tool_overrides: Option<&'a [ToolConfig]>,
}
/// Without the `cursor` feature no flavor is representable: the alternate flavors re-select toolset presets and templates that are compiled out.
/// This stub keeps ungated call sites compiling.
pub fn subagent_harness_flavor_is_representable(_agent_type: &str) -> bool {
    false
}
/// Apply the production parent/harness-dependent child toolset selection.
pub fn apply_harness_toolset(
    #[allow(unused_variables)] subagent_type: &str,
    context: &HarnessToolsetContext<'_>,
    definition: &mut AgentDefinition,
) {
    let flavor_agent = context.harness_override.or_else(|| {
        context
            .parent_agent_name
            .filter(|name| subagent_harness_flavor_is_representable(name))
            .or(context.parent_model_agent_type)
    });
    if flavor_agent.is_some_and(subagent_harness_flavor_is_representable) {
    } else if let Some(file_tools) = context.file_tool_overrides {
        definition.override_file_tools(file_tools.to_vec());
    }
}
/// Discover the same project/builtin/user/plugin definition used by production, with session CLI definitions as the final fallback.
pub fn discover_agent_definition(
    subagent_type: &str,
    context: &DefinitionResolutionContext<'_>,
) -> Option<AgentDefinition> {
    xai_grok_agent::discovery::by_name_in_cwd_with_plugins(
        subagent_type,
        context.cwd,
        context.plugins,
    )
    .or_else(|| {
        context
            .cli_agents
            .iter()
            .find(|definition| definition.name == subagent_type)
            .cloned()
    })
}
/// Sorted agent names the model can request under the current discovery context.
pub fn available_agent_names(context: &DefinitionResolutionContext<'_>) -> Vec<String> {
    let mut available: Vec<String> = xai_grok_agent::discovery::all_subagents_with_plugins(
        context.cwd,
        context.toggles,
        context.plugins,
    )
    .into_iter()
    .map(|entry| entry.name)
    .collect();
    for definition in context.cli_agents {
        if context
            .toggles
            .get(&definition.name)
            .copied()
            .unwrap_or(true)
            && !available.contains(&definition.name)
        {
            available.push(definition.name.clone());
        }
    }
    available.sort();
    available
}
/// Apply the production toggle and parent allow-list gates.
pub fn gate_agent_definition(
    subagent_type: &str,
    context: &DefinitionResolutionContext<'_>,
) -> Result<(), ResolutionError> {
    if !context.toggles.get(subagent_type).copied().unwrap_or(true) {
        return Err(ResolutionError::Disabled {
            subagent_type: subagent_type.to_string(),
        });
    }
    if let Some(allowed) = context.allowed_types
        && !allowed
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(subagent_type))
    {
        return Err(ResolutionError::NotAllowed {
            subagent_type: subagent_type.to_string(),
            allowed: allowed.to_vec(),
        });
    }
    Ok(())
}
/// Validate discovery, toggle, and allow-list gates without cloning definitions.
pub fn validate_agent_name(
    subagent_type: &str,
    context: &DefinitionValidationContext<'_>,
) -> Result<(), ResolutionError> {
    let resolves = context
        .cli_agent_names
        .iter()
        .any(|name| name == subagent_type)
        || xai_grok_agent::discovery::by_name_in_cwd_with_plugins(
            subagent_type,
            context.cwd,
            context.plugins,
        )
        .is_some();
    if !resolves {
        let mut available: Vec<String> = xai_grok_agent::discovery::all_subagents_with_plugins(
            context.cwd,
            context.toggles,
            context.plugins,
        )
        .into_iter()
        .map(|entry| entry.name)
        .collect();
        for name in context.cli_agent_names {
            if context.toggles.get(name).copied().unwrap_or(true) && !available.contains(name) {
                available.push(name.clone());
            }
        }
        available.sort();
        return Err(ResolutionError::Unknown {
            subagent_type: subagent_type.to_owned(),
            available,
        });
    }
    let gate_context = DefinitionResolutionContext {
        cwd: context.cwd,
        plugins: context.plugins,
        cli_agents: &[],
        toggles: context.toggles,
        allowed_types: context.allowed_types,
    };
    gate_agent_definition(subagent_type, &gate_context)
}
/// Discover and gate one production agent definition.
pub fn resolve_agent_definition(
    subagent_type: &str,
    context: &DefinitionResolutionContext<'_>,
) -> Result<AgentDefinition, ResolutionError> {
    let definition = discover_agent_definition(subagent_type, context).ok_or_else(|| {
        ResolutionError::Unknown {
            subagent_type: subagent_type.to_string(),
            available: available_agent_names(context),
        }
    })?;
    gate_agent_definition(subagent_type, context)?;
    Ok(definition)
}
/// Resolve the role selected by production: type-specific first, then persona.
pub fn select_role<'a>(
    subagent_type: &str,
    overrides: &SubagentRuntimeOverrides,
    roles: &'a HashMap<String, SubagentRole>,
) -> (Option<&'a SubagentRole>, Option<String>) {
    if let Some(role) = roles.get(subagent_type) {
        return (Some(role), Some(subagent_type.to_string()));
    }
    let Some(persona) = overrides.persona.as_deref() else {
        return (None, None);
    };
    match roles.get(persona) {
        Some(role) => (Some(role), Some(persona.to_string())),
        None => (None, None),
    }
}
/// Fill runtime values whose defaults live on the resolved agent definition.
pub fn apply_definition_runtime_defaults(
    runtime: &mut EffectiveRuntimeConfig,
    definition: &AgentDefinition,
) {
    if runtime.capability_mode.is_none() {
        runtime.capability_mode = definition.capability_mode;
    }
    if runtime.reasoning_effort.is_none() {
        runtime.reasoning_effort = definition
            .effort
            .map(|effort| <&str>::from(effort).to_string());
    }
    if runtime.isolation == SubagentIsolationMode::None
        && definition.isolation == Some(IsolationMode::Worktree)
    {
        runtime.isolation = SubagentIsolationMode::Worktree;
    }
}
/// L1 only. One already-named host command, one already-named path read,
/// one asked-for report quote, one already-named one-line edit.
pub const L1_FAST_PATH_TEXT: &str = "one already-named host command, one already-named path read, one asked-for report quote, one already-named one-line edit";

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
///
/// `parent_depth` is the spawner. `child_depth` is the depth the child will
/// run at. An L2 spawn is an L3 specialist even when `child_depth` is still
/// under `max_depth`.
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

/// Native `spawn_subagent` (Task) as the nested L2 list must advertise it.
/// GitHub #236: injection, not retain-only. Explore and other child toolsets omit Task.
fn native_spawn_subagent_tool() -> ToolConfig {
    ToolConfig::from(&xai_grok_tools::implementations::grok_build::TaskTool)
        .with_name("spawn_subagent")
        .with_param_rename("run_in_background", "background")
}

fn toolset_has_native_spawn_subagent(tools: &[ToolConfig]) -> bool {
    tools.iter().any(|tool| {
        tool.kind == Some(ToolKind::Task)
            || tool.name_override.as_deref() == Some("spawn_subagent")
            || tool.id.rsplit(':').next() == Some("task")
    })
}

/// Apply capability filtering and recursion depth to the exact production definition toolset.
pub fn apply_child_tool_policy(
    definition: &mut AgentDefinition,
    capability_mode: Option<SubagentCapabilityMode>,
    allow_nested_subagents: bool,
) {
    if let Some(mode) = capability_mode {
        mode.filter_tool_config(&mut definition.tool_config);
    }
    if !allow_nested_subagents {
        definition
            .tool_config
            .tools
            .retain(|tool| tool.kind != Some(ToolKind::Task));
        prune_orphaned_background_task_tools(&mut definition.tool_config);
    } else {
        // GitHub #236: an L2 spawned from L1 must have native spawn_subagent.
        // Retain is not enough when the child toolset never declared Task.
        if !toolset_has_native_spawn_subagent(&definition.tool_config.tools) {
            definition
                .tool_config
                .tools
                .push(native_spawn_subagent_tool());
        }
        // 0016 Clause 4.5: an L2 coordinator must not grep, read, edit, or write.
        // general-purpose is a coordinator L2, not an exception.
        // SubagentCapabilityMode::All is the explicit full-tool escape.
        if !matches!(capability_mode, Some(SubagentCapabilityMode::All)) {
            definition.tool_config.tools.retain(|tool| {
                !matches!(
                    tool.kind,
                    Some(ToolKind::Search | ToolKind::Read | ToolKind::Edit | ToolKind::Write)
                )
            });
        }
    }
    definition.tool_config.tools.retain(|tool| {
        !xai_grok_tools::implementations::grok_build::is_workflow_tool(tool.kind, &tool.id)
    });
}
/// Resolve runtime overrides and definition defaults in the production order.
pub fn resolve_runtime_config(
    subagent_type: &str,
    overrides: &SubagentRuntimeOverrides,
    roles: &HashMap<String, SubagentRole>,
    personas: &HashMap<String, SubagentPersona>,
    cwd: Option<&Path>,
    definition: &AgentDefinition,
) -> EffectiveRuntimeConfig {
    let (role, role_name) = select_role(subagent_type, overrides, roles);
    let mut runtime = crate::resolve_effective_overrides(overrides, role, personas, cwd, role_name);
    apply_definition_runtime_defaults(&mut runtime, definition);
    runtime
}
/// Render the same full subagent base template and definition body the production `AgentBuilder` uses.
/// This serves runtimes that expose only finalized tool names rather than a complete `ToolBridge`.
pub fn render_subagent_system_prompt(
    definition: &AgentDefinition,
    runtime: &EffectiveRuntimeConfig,
    renderer: &TemplateRenderer,
    working_directory: &Path,
) -> Option<String> {
    let context = PromptContext {
        prompt_mode: definition.prompt_mode.clone(),
        audience: PromptAudience::Subagent,
        prompt_body: definition.prompt_body.clone(),
        include_browser_verification: definition.include_browser_verification(),
        system_prompt: definition.system_prompt.clone(),
        role_instructions: runtime.role_prompt.clone(),
        persona_instructions: runtime.persona_instructions.clone(),
        os_name: Some(format!(
            "{} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
        shell_path: std::env::var("SHELL").ok(),
        working_directory: Some(working_directory.to_string_lossy().into_owned()),
        current_date: Some(jiff::ZonedDateTime::now().strftime("%Y-%m-%d").to_string()),
        is_non_interactive: true,
        ..Default::default()
    };
    context.render_with_renderer(renderer)
}
/// Render project instructions as the child's prepended user message.
///
/// `paths` is the parent's `[paths]` config, so the child sees the same configured rules.
pub async fn render_subagent_initial_user_message(
    definition: &AgentDefinition,
    working_directory: &Path,
    compat: CompatConfig,
    paths: &xai_grok_agent::prompt::paths::PathsConfig,
    project_trusted: bool,
) -> Option<String> {
    if !definition.agents_md {
        return None;
    }
    let agents_md_files = xai_grok_agent::prompt::agents_md::read_agents_config_with_paths(
        &working_directory.to_string_lossy(),
        compat,
        paths,
        project_trusted,
    )
    .await;
    PromptContext {
        audience: PromptAudience::Subagent,
        system_prompt: definition.system_prompt.clone(),
        agents_md_files,
        ..Default::default()
    }
    .agents_md_user_reminder()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn context<'a>(
        cwd: &'a Path,
        toggles: &'a HashMap<String, bool>,
    ) -> DefinitionResolutionContext<'a> {
        DefinitionResolutionContext {
            cwd,
            plugins: None,
            cli_agents: &[],
            toggles,
            allowed_types: None,
        }
    }
    #[test]
    fn nested_spawn_allowed_keeps_l2_and_blocks_l3_at_default_max() {
        assert!(
            nested_spawn_allowed(1, 2),
            "depth 1 with max 2 is a first-level nested coordinator and must keep spawn_subagent"
        );
        assert!(
            !nested_spawn_allowed(2, 2),
            "depth 2 with max 2 is L3 and must not spawn L4"
        );
        assert!(
            !nested_spawn_allowed(1, 1),
            "explicit max 1 is L1-only spawn"
        );
    }

    /// Unset ceiling admits an L3. Explicit operator max depth 1 does not.
    /// A default of 1 strips spawn_subagent from an L2 and does not admit an L3.
    #[test]
    fn unset_max_depth_l2_tool_list_includes_spawn_subagent_and_l3_cannot_spawn() {
        let max_depth = xai_grok_tools::implementations::grok_build::task::MAX_SUBAGENT_DEPTH;
        assert_eq!(
            max_depth, 2,
            "unset ceiling must be 2 (L1 spawns L2, L2 spawns L3). A default of 1 strips spawn_subagent from an L2"
        );

        assert!(
            spawned_agent_may_spawn(0, 1, max_depth),
            "unset config: L1 admits an L2 that may spawn"
        );
        let mut l2 = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut l2, None, spawned_agent_may_spawn(0, 1, max_depth));
        assert!(
            l2.tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "unset config: an L2 tool list includes spawn_subagent"
        );

        assert!(
            matches!(
                admit_spawn(1, max_depth),
                SpawnAdmission::Allow {
                    layer: SpawnedLayer::L3Specialist,
                    may_spawn: false,
                    ..
                }
            ),
            "unset config: an L3 is admitted and cannot spawn an L4"
        );
        let mut l3 = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut l3, None, spawned_agent_may_spawn(1, 2, max_depth));
        assert!(
            !l3.tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "unset config: an L3 tool list does not include spawn_subagent"
        );
        assert!(
            matches!(admit_spawn(2, max_depth), SpawnAdmission::RejectDepthLimit),
            "unset config: an L3 cannot spawn an L4"
        );

        assert!(
            !spawned_agent_may_spawn(0, 1, 1),
            "explicit operator max_depth = 1: an L2 may not spawn"
        );
        let mut explicit = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut explicit, None, spawned_agent_may_spawn(0, 1, 1));
        assert!(
            !explicit
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "explicit operator max_depth = 1: an L2 tool list omits spawn_subagent"
        );
        assert!(
            matches!(admit_spawn(1, 1), SpawnAdmission::RejectDepthLimit),
            "explicit operator max_depth = 1 does not admit an L3"
        );
    }

    /// Operator: "L2s should not be able to spawn other L2s."
    /// "They can only spawn L3s."
    /// Only L1 spawns L2s.
    #[test]
    fn only_l1_spawns_l2_l2_spawn_is_l3_specialist_that_cannot_spawn() {
        assert!(
            matches!(
                admit_spawn(0, 2),
                SpawnAdmission::Allow {
                    layer: SpawnedLayer::L2Coordinator,
                    may_spawn: true,
                    ..
                }
            ),
            "Only L1 spawns L2s."
        );
        assert!(spawned_agent_may_spawn(0, 1, 2), "Only L1 spawns L2s.");
        let mut l2 = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut l2, None, spawned_agent_may_spawn(0, 1, 2));
        assert!(
            l2.tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "Only L1 spawns L2s. The L2 coordinator must keep spawn_subagent."
        );

        // Coordinator request (grok-build / general-purpose) from an L2.
        // Numeric depth 1 is still under max 2. That must not create an L2.
        assert!(
            matches!(
                admit_spawn(1, 2),
                SpawnAdmission::Allow {
                    layer: SpawnedLayer::L3Specialist,
                    may_spawn: false,
                    ..
                }
            ),
            "L2s should not be able to spawn other L2s. They can only spawn L3s."
        );
        assert!(
            !spawned_agent_may_spawn(1, 1, 2),
            "L2s should not be able to spawn other L2s. They can only spawn L3s."
        );
        let mut forced = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut forced, None, spawned_agent_may_spawn(1, 1, 2));
        assert!(
            !forced
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "A coordinator request from an L2 is forced to a specialist that cannot spawn."
        );
        assert!(
            forced
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "They can only spawn L3s. The specialist keeps implement tools."
        );
    }

    /// Operator: "L3s cannot spawn L4s or other L3s."
    /// GitHub #224: L3 still cannot spawn. There is no L4. MAX_SUBAGENT_DEPTH stays 2.
    #[test]
    fn l3_cannot_spawn_l4_or_another_l3() {
        assert!(
            matches!(admit_spawn(2, 2), SpawnAdmission::RejectDepthLimit),
            "L3s cannot spawn L4s or other L3s."
        );
        assert!(
            matches!(admit_spawn(3, 2), SpawnAdmission::RejectDepthLimit),
            "L3s cannot spawn L4s or other L3s."
        );
        assert!(
            !spawned_agent_may_spawn(2, 2, 2),
            "L3s cannot spawn L4s or other L3s."
        );
        assert!(
            !spawned_agent_may_spawn(2, 3, 2),
            "L3s cannot spawn L4s or other L3s."
        );
        assert!(
            !nested_spawn_allowed(2, 2),
            "L3s cannot spawn L4s or other L3s."
        );
    }

    /// Named contract: an L2 grok-build coordinator keeps spawn_subagent.
    #[test]
    fn l2_grok_build_child_tool_policy_keeps_spawn_subagent() {
        let mut definition = AgentDefinition::default_grok_build();
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "premise: grok-build ships a Task tool"
        );
        apply_child_tool_policy(&mut definition, None, true);
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "L2 must keep spawn_subagent (Task) so it can spawn L3"
        );
    }

    /// GitHub #236: retain-only left explore (and any child toolset without Task)
    /// with todo_write / wait / kill and no native spawn_subagent. The model then
    /// called search_tool / use_tool spawn_subagent as if spawn were MCP.
    #[test]
    fn l2_spawned_from_l1_injects_native_spawn_subagent_when_toolset_omitted_it() {
        let max_depth = xai_grok_tools::implementations::grok_build::task::MAX_SUBAGENT_DEPTH;
        assert_eq!(max_depth, 2, "MAX_SUBAGENT_DEPTH stays 2");
        let mut explore = AgentDefinition::explore();
        assert!(
            !explore
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "premise: explore omits Task so retain-only cannot advertise spawn_subagent"
        );
        apply_child_tool_policy(&mut explore, None, spawned_agent_may_spawn(0, 1, max_depth));
        assert!(
            toolset_has_native_spawn_subagent(&explore.tool_config.tools),
            "an L2 spawned from L1 must have native spawn_subagent; ids={:?}",
            explore
                .tool_config
                .tools
                .iter()
                .map(|tool| tool.id.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            explore
                .tool_config
                .tools
                .iter()
                .find(|tool| tool.kind == Some(ToolKind::Task))
                .and_then(|tool| tool.name_override.as_deref()),
            Some("spawn_subagent"),
            "injected Task must advertise as native spawn_subagent, not MCP use_tool"
        );
    }

    /// GitHub #236: injection is depth-1 only. An L3 still cannot spawn. There is no L4.
    #[test]
    fn l3_does_not_get_injected_spawn_subagent() {
        let max_depth = xai_grok_tools::implementations::grok_build::task::MAX_SUBAGENT_DEPTH;
        let mut explore = AgentDefinition::explore();
        apply_child_tool_policy(&mut explore, None, spawned_agent_may_spawn(1, 2, max_depth));
        assert!(
            !toolset_has_native_spawn_subagent(&explore.tool_config.tools),
            "an L3 still cannot spawn; ids={:?}",
            explore
                .tool_config
                .tools
                .iter()
                .map(|tool| tool.id.as_str())
                .collect::<Vec<_>>()
        );
        let mut grok = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut grok, None, spawned_agent_may_spawn(1, 2, max_depth));
        assert!(
            !grok
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "L3 grok-build must not keep spawn_subagent"
        );
    }

    /// Named contract: at max depth, Task is stripped and bash lifecycle stays.
    /// That is the live nested overlay: wait/kill present, spawn_subagent gone.
    #[test]
    fn max_depth_child_tool_policy_strips_spawn_subagent_and_keeps_bash_lifecycle() {
        let mut definition = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut definition, None, false);
        let ids: Vec<&str> = definition
            .tool_config
            .tools
            .iter()
            .map(|tool| tool.id.as_str())
            .collect();
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "max-depth child must not get spawn_subagent; ids={ids:?}"
        );
        assert!(
            ids.iter().any(|id| id.ends_with(":run_terminal_cmd")),
            "bash must remain so the child can still work; ids={ids:?}"
        );
        assert!(
            ids.iter()
                .any(|id| id.ends_with(":get_task_output") || id.ends_with(":wait_tasks")),
            "background wait tools stay when bash can still spawn background work; ids={ids:?}"
        );
    }

    // GitHub #141. Operator: "It's not process feedback, actually. It's a bug."
    // "It's doing too much work in L2 and not using L3s." The 2026-08-20
    // "easy work on L2" pin is superseded.

    /// Named contract: L2 implement coordinator with capability_mode None
    /// must not get SearchReplace (Edit) or Write.
    #[test]
    fn l2_implement_coordinator_capability_none_strips_search_replace() {
        let mut definition = AgentDefinition::default_grok_build();
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "premise: grok-build ships SearchReplace (Edit)"
        );
        apply_child_tool_policy(&mut definition, None, true);
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "L2 implement coordinator with capability_mode None must not SearchReplace; spawn L3"
        );
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Write)),
            "L2 implement coordinator with capability_mode None must not Write; spawn L3"
        );
    }

    /// Named contract: L2 implement coordinator with capability_mode None
    /// must not Grep or ReadFile.
    #[test]
    fn l2_implement_coordinator_capability_none_strips_grep_and_read_file() {
        let mut definition = AgentDefinition::default_grok_build();
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "premise: grok-build ships Grep (Search)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "premise: grok-build ships ReadFile (Read)"
        );
        apply_child_tool_policy(&mut definition, None, true);
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "L2 implement coordinator with capability_mode None must not Grep; spawn L3"
        );
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "L2 implement coordinator with capability_mode None must not ReadFile; spawn L3"
        );
    }

    /// Named contract: a coordinator L2 whose definition is general-purpose
    /// still must not Grep, ReadFile, SearchReplace, or Write. 0016 Clause 4.5
    /// is not grok-build-only. Keep spawn_subagent, wait, and kill.
    #[test]
    fn l2_general_purpose_coordinator_capability_none_strips_grep_and_read_file() {
        let mut definition = AgentDefinition::general_purpose();
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "premise: general-purpose ships Grep (Search)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "premise: general-purpose ships ReadFile (Read)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "premise: general-purpose ships SearchReplace (Edit)"
        );
        apply_child_tool_policy(&mut definition, None, true);
        let ids: Vec<&str> = definition
            .tool_config
            .tools
            .iter()
            .map(|tool| tool.id.as_str())
            .collect();
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "L2 general-purpose coordinator must not Grep; spawn L3; ids={ids:?}"
        );
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "L2 general-purpose coordinator must not ReadFile; spawn L3; ids={ids:?}"
        );
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "L2 general-purpose coordinator must not SearchReplace; spawn L3; ids={ids:?}"
        );
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Write)),
            "L2 general-purpose coordinator must not Write; spawn L3; ids={ids:?}"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "L2 general-purpose coordinator must keep spawn_subagent (Task); ids={ids:?}"
        );
        assert!(
            ids.iter()
                .any(|id| id.ends_with(":get_task_output") || id.ends_with(":wait_tasks")),
            "L2 general-purpose coordinator must keep wait; ids={ids:?}"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::KillTaskAction))
                || ids.iter().any(|id| id.ends_with(":kill_task")),
            "L2 general-purpose coordinator must keep kill; ids={ids:?}"
        );
    }

    /// Named contract: SubagentCapabilityMode::All is the explicit full-tool
    /// escape for a general-purpose L2, same as for grok-build.
    #[test]
    fn l2_general_purpose_capability_mode_all_keeps_edit_grep_read() {
        let mut definition = AgentDefinition::general_purpose();
        apply_child_tool_policy(&mut definition, Some(SubagentCapabilityMode::All), true);
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "L2 general-purpose with SubagentCapabilityMode::All must keep SearchReplace (Edit)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "L2 general-purpose with SubagentCapabilityMode::All must keep Grep (Search)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "L2 general-purpose with SubagentCapabilityMode::All must keep ReadFile (Read)"
        );
    }

    /// Named contract: stripping implement tools must not take spawn_subagent,
    /// wait, or kill away from the L2 coordinator.
    #[test]
    fn l2_implement_coordinator_still_keeps_spawn_subagent() {
        let mut definition = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut definition, None, true);
        let ids: Vec<&str> = definition
            .tool_config
            .tools
            .iter()
            .map(|tool| tool.id.as_str())
            .collect();
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "L2 implement coordinator must keep spawn_subagent (Task); ids={ids:?}"
        );
        assert!(
            ids.iter()
                .any(|id| id.ends_with(":get_task_output") || id.ends_with(":wait_tasks")),
            "L2 implement coordinator must keep wait / get_command_or_subagent_output; ids={ids:?}"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::KillTaskAction))
                || ids.iter().any(|id| id.ends_with(":kill_task")),
            "L2 implement coordinator must keep kill; ids={ids:?}"
        );
    }

    /// Named contract: L3 at max depth keeps SearchReplace and Grep. Task is gone.
    #[test]
    fn l3_at_max_depth_keeps_search_replace_and_grep_without_task() {
        let mut definition = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut definition, None, false);
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "L3 at max depth must keep SearchReplace (Edit) so it can implement"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "L3 at max depth must keep Grep (Search) so it can implement"
        );
        assert!(
            !definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Task)),
            "L3 at max depth must not get spawn_subagent (Task)"
        );
    }

    /// Named contract: capability_mode All is the existing full-tool escape.
    /// L2 keeps Edit, Grep, and Read.
    #[test]
    fn l2_capability_mode_all_keeps_edit_grep_read() {
        let mut definition = AgentDefinition::default_grok_build();
        apply_child_tool_policy(&mut definition, Some(SubagentCapabilityMode::All), true);
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Edit)),
            "L2 with SubagentCapabilityMode::All must keep SearchReplace (Edit)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Search)),
            "L2 with SubagentCapabilityMode::All must keep Grep (Search)"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "L2 with SubagentCapabilityMode::All must keep ReadFile (Read)"
        );
    }

    #[test]
    fn builtin_explore_uses_production_read_only_toolset() {
        let cwd = tempfile::tempdir().unwrap();
        let toggles = HashMap::new();
        let mut definition =
            resolve_agent_definition("explore", &context(cwd.path(), &toggles)).unwrap();
        apply_child_tool_policy(&mut definition, None, false);
        let kinds: Vec<Option<ToolKind>> = definition
            .tool_config
            .tools
            .iter()
            .map(|tool| tool.kind)
            .collect();
        assert!(kinds.contains(&Some(ToolKind::Read)));
        assert!(kinds.contains(&Some(ToolKind::Search)));
        assert!(!kinds.contains(&Some(ToolKind::Execute)));
        assert!(!kinds.contains(&Some(ToolKind::Task)));
        assert!(!kinds.contains(&Some(ToolKind::Workflow)));
    }
    #[test]
    fn general_purpose_definition_omits_workflow() {
        let cwd = tempfile::tempdir().unwrap();
        let toggles = HashMap::new();
        let definition =
            resolve_agent_definition("general-purpose", &context(cwd.path(), &toggles)).unwrap();
        assert!(
            definition.tool_config.tools.iter().all(|tool| {
                !xai_grok_tools::implementations::grok_build::is_workflow_tool(tool.kind, &tool.id)
            }),
            "general-purpose must declare its own list without workflow"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Read)),
            "general-purpose must keep the rest of the grok-build child tools"
        );
    }
    #[test]
    fn child_tool_policy_strips_workflow_and_keeps_other_tools() {
        let cwd = tempfile::tempdir().unwrap();
        let toggles = HashMap::new();
        let mut definition =
            resolve_agent_definition("general-purpose", &context(cwd.path(), &toggles)).unwrap();
        definition
            .tool_config
            .tools
            .push((&xai_grok_tools::implementations::grok_build::WorkflowTool).into());
        let before: Vec<String> = definition
            .tool_config
            .tools
            .iter()
            .map(|tool| tool.id.clone())
            .collect();
        apply_child_tool_policy(&mut definition, Some(SubagentCapabilityMode::All), true);
        let after: Vec<String> = definition
            .tool_config
            .tools
            .iter()
            .map(|tool| tool.id.clone())
            .collect();
        assert!(
            !after
                .iter()
                .any(|id| id.ends_with(":workflow") || id == "workflow")
        );
        let expected: Vec<String> = before
            .into_iter()
            .filter(|id| !id.ends_with(":workflow") && id != "workflow")
            .collect();
        assert_eq!(after, expected);
    }
    #[test]
    fn custom_definition_cannot_keep_workflow_after_child_policy() {
        let mut definition = AgentDefinition::general_purpose();
        definition
            .tool_config
            .tools
            .push((&xai_grok_tools::implementations::grok_build::WorkflowTool).into());
        apply_child_tool_policy(&mut definition, None, true);
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .any(|tool| tool.kind == Some(ToolKind::Execute)),
            "unrelated tools must remain"
        );
        assert!(
            definition
                .tool_config
                .tools
                .iter()
                .all(|tool| tool.kind != Some(ToolKind::Workflow))
        );
    }
    #[test]
    fn kindless_workflow_id_is_stripped_by_child_policy() {
        let mut definition = AgentDefinition::general_purpose();
        definition
            .tool_config
            .tools
            .push(ToolConfig::from_id("GrokBuild:workflow"));
        apply_child_tool_policy(&mut definition, None, true);
        assert!(definition.tool_config.tools.iter().all(|tool| {
            tool.kind != Some(ToolKind::Workflow)
                && tool.id.rsplit(':').next()
                    != Some(xai_grok_tools::implementations::grok_build::WORKFLOW_TOOL_NAME)
        }));
    }
    #[test]
    fn gates_disabled_and_not_allowed_definitions() {
        let cwd = tempfile::tempdir().unwrap();
        let toggles = HashMap::from([("explore".to_string(), false)]);
        let disabled = context(cwd.path(), &toggles);
        assert!(matches!(
            resolve_agent_definition("explore", &disabled),
            Err(ResolutionError::Disabled { .. })
        ));
        let allowed = ["plan".to_string()];
        let toggles = HashMap::new();
        let restricted = DefinitionResolutionContext {
            allowed_types: Some(&allowed),
            ..context(cwd.path(), &toggles)
        };
        assert!(matches!(
            resolve_agent_definition("explore", &restricted),
            Err(ResolutionError::NotAllowed { .. })
        ));
    }
    #[test]
    fn definition_defaults_fill_runtime_without_overwriting_explicit_values() {
        let cwd = tempfile::tempdir().unwrap();
        let toggles = HashMap::new();
        let mut definition =
            resolve_agent_definition("explore", &context(cwd.path(), &toggles)).unwrap();
        definition.isolation = Some(IsolationMode::Worktree);
        let mut runtime = EffectiveRuntimeConfig::default();
        apply_definition_runtime_defaults(&mut runtime, &definition);
        assert_eq!(runtime.isolation, SubagentIsolationMode::Worktree);
    }
    #[test]
    fn full_prompt_uses_production_subagent_template_and_body() {
        let cwd = tempfile::tempdir().unwrap();
        let toggles = HashMap::new();
        let definition =
            resolve_agent_definition("explore", &context(cwd.path(), &toggles)).unwrap();
        let renderer = TemplateRenderer::new(
            HashMap::from([
                (ToolKind::Read, "read_x".to_string()),
                (ToolKind::List, "list_x".to_string()),
                (ToolKind::Search, "search_x".to_string()),
            ]),
            HashMap::new(),
        );
        let prompt = render_subagent_system_prompt(
            &definition,
            &EffectiveRuntimeConfig::default(),
            &renderer,
            cwd.path(),
        )
        .unwrap();
        assert!(prompt.contains("<project_instructions_spec>"));
        assert!(prompt.contains(&format!("Workspace Path: {}", cwd.path().display())));
        assert!(!prompt.contains("${{"));
    }
    #[tokio::test]
    async fn initial_user_message_contains_project_instructions() {
        let cwd = tempfile::tempdir().unwrap();
        std::fs::write(cwd.path().join("AGENTS.md"), "Use the project contract.").unwrap();
        let toggles = HashMap::new();
        let definition =
            resolve_agent_definition("explore", &context(cwd.path(), &toggles)).unwrap();
        let message = render_subagent_initial_user_message(
            &definition,
            cwd.path(),
            CompatConfig::default(),
            &xai_grok_agent::prompt::paths::PathsConfig::default(),
            true,
        )
        .await
        .unwrap();
        assert!(message.contains("Use the project contract."));
    }
}
