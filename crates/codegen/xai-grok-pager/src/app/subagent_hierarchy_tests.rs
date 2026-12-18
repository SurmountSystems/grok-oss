//! Issue 295: L1 lists only L2 coordinators; L2 views list L3s labeled L3.
//!
//! These tests encode the Operator-facing subagent tree against real
//! [`SubagentInfo`] / [`AgentView`] fields. Spawn writes depth 1 for an L2
//! and depth 2 for an L3. There is no `is_host_task` bit: a running host
//! task is `TasksPane::is_running_host_task` after
//! [`AgentView::refresh_subagents_list_from_live_host_tasks`]. A running
//! host task is not a Subagents dock row.

use super::test_support::make_info;
use super::*;
use crate::app::agent_view::test_fixtures::{make_agent, running_subagent_info};
use crate::app::agent_view::{AgentView, ChildLink};
use agent_client_protocol::v1::schema as acp;
use std::collections::HashSet;
use std::sync::Arc;

const L1: &str = "sess-l1";
const L2: &str = "sess-l2";
const L3: &str = "sess-l3";
const HOST: &str = "host-task-1";

fn info_at(
    child: &str,
    parent: &str,
    depth: u32,
    description: &str,
    persona: Option<&str>,
) -> SubagentInfo {
    let mut info = make_info();
    info.subagent_id = Arc::from(format!("sa-{child}"));
    info.child_session_id = Arc::from(child);
    info.description = Arc::from(description);
    info.subagent_type = Arc::from("general-purpose");
    info.attempt.parent_session_id = Some(Arc::from(parent));
    info.attempt.depth = Some(depth);
    info.attempt.persona = persona.map(Arc::from);
    info
}

fn l1_subagent_list_sids(agent: &AgentView) -> Vec<String> {
    live_subagent_list(agent.subagent_sessions.values())
        .into_iter()
        .map(|info| info.child_session_id.to_string())
        .collect()
}

fn l2_child_sids(agent: &AgentView, l2: &str) -> Vec<String> {
    l3_rows_for_l2(agent.subagent_sessions.values(), l2)
        .into_iter()
        .map(|info| info.child_session_id.to_string())
        .collect()
}

fn child_ids(agent: &AgentView) -> HashSet<&str> {
    agent
        .subagent_sessions
        .values()
        .map(|info| info.child_session_id.as_ref())
        .collect()
}

fn dock_sids(agent: &AgentView) -> Vec<String> {
    agent
        .dock_subagent_rows()
        .into_iter()
        .map(|(sid, _, _)| sid)
        .collect()
}

/// Overlay-closed spawn whose wire parent is L1. Product must still attach
/// the child under the last L2.
fn insert_spawn_named_parent(
    agent: &mut AgentView,
    child: &str,
    named_parent: &str,
    description: &str,
) {
    let mut info = running_subagent_info(child);
    info.description = Arc::from(description);
    if let Some(parent) = agent.subagent_sessions.get(named_parent) {
        info.attempt.depth = Some(parent.attempt.depth.unwrap_or(1).saturating_add(1));
        info.attempt.parent_session_id = Some(Arc::from(named_parent));
    } else {
        // Overlay closed; wire parent is L1 (not in the registry).
        info.attempt.depth = Some(2);
        info.attempt.parent_session_id = Some(Arc::from(named_parent));
        adopt_l1_named_l3_parent(&mut info, &agent.subagent_sessions);
    }
    agent.subagent_sessions.insert(child.to_string(), info);
}

fn assert_type_contains_layer(label: &str, layer: &str, other: &str, sid: &str) {
    assert!(
        label.contains(layer),
        "painted type must contain {layer}; got {label:?}"
    );
    assert!(
        !label.contains(other),
        "painted type must not contain {other}; got {label:?}"
    );
    assert!(
        !label.contains(sid),
        "painted type must not dump the session id {sid}; got {label:?}"
    );
}

/// L1 dock / list shows only direct L2 coordinators, never L3s and never
/// host-task rows mixed into the subagent tree.
#[test]
fn l1_subagent_list_shows_only_direct_l2_children() {
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(L1));
    agent
        .subagent_sessions
        .insert(L2.to_string(), info_at(L2, L1, 1, "coordinator", None));
    agent
        .subagent_sessions
        .insert(L3.to_string(), info_at(L3, L2, 2, "implementer", None));
    agent
        .subagent_sessions
        .insert(HOST.to_string(), info_at(HOST, L1, 2, "host-task", None));
    agent.refresh_subagents_list_from_live_host_tasks();

    assert!(
        agent.tasks.is_running_host_task(HOST),
        "product marks a running host task via is_running_host_task, not an is_host_task field"
    );

    let dock = dock_sids(&agent);
    assert_eq!(
        dock,
        vec![L2.to_string()],
        "L1 dock session ids must be the L2 only; L3 {L3} and host-task {HOST} must be absent"
    );
    let pane_ids = agent.tasks.listed_agent_session_ids();
    assert_eq!(
        pane_ids,
        vec![L2.to_string()],
        "L1 tasks listed_agent_session_ids must be the L2 only; HOST must be absent"
    );
    assert!(
        !dock.contains(&HOST.to_string()) && !pane_ids.contains(&HOST.to_string()),
        "host-task {HOST} must be absent from L1 dock and tasks list; dock={dock:?} pane={pane_ids:?}"
    );

    let listed = l1_subagent_list_sids(&agent);
    assert_eq!(
        listed,
        vec![L2.to_string()],
        "L1 must list only its L2 coordinators; L3 {L3} and host-task {HOST} must not appear"
    );
    assert!(
        !listed.contains(&L3.to_string()),
        "L3 session {L3} must not appear on the L1 subagent list"
    );
    assert!(
        !listed.contains(&HOST.to_string()),
        "host-task {HOST} must not appear on the L1 subagent list"
    );
    let ids = child_ids(&agent);
    assert!(
        is_l2_list_row(agent.subagent_sessions.get(L2).expect("l2"), &ids),
        "depth 1 coordinator must be an L2 list row"
    );
    assert!(
        !is_l2_list_row(agent.subagent_sessions.get(L3).expect("l3"), &ids),
        "depth 2 specialist must not be an L2 list row"
    );
    assert!(
        !is_l2_list_row(agent.subagent_sessions.get(HOST).expect("host"), &ids),
        "depth 2 host-task row must not be an L2 list row"
    );
}

/// Inside an L2 view, L3 rows are labeled L3, not L2 and not a raw session id.
#[test]
fn l3_rows_are_labeled_l3_inside_their_l2() {
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(L1));
    agent
        .subagent_sessions
        .insert(L2.to_string(), info_at(L2, L1, 1, "coordinator", None));
    agent
        .subagent_sessions
        .insert(L3.to_string(), info_at(L3, L2, 2, "implementer", None));
    agent.tasks.set_overlay_l2_session_id(Some(L2));
    agent.refresh_subagents_list_from_live_host_tasks();

    assert_eq!(
        dock_sids(&agent),
        vec![L3.to_string()],
        "L2 overlay dock lists that L2's L3 specialists"
    );
    assert_eq!(
        agent.tasks.listed_agent_session_ids(),
        vec![L3.to_string()],
        "L2 overlay tasks pane lists that L2's L3 specialists"
    );

    let dock_label = agent
        .dock_type_label(L3)
        .expect("L3 dock type_label is painted");
    assert_type_contains_layer(&dock_label, "L3", "L2", L3);
    assert!(
        !dock_label.starts_with("implementer"),
        "L3 dock type must not be a prompt-prefix dump; got {dock_label:?}"
    );

    let pane_label = agent
        .tasks
        .listed_agent_type_label(L3)
        .expect("L3 tasks type_label is painted");
    assert_type_contains_layer(pane_label, "L3", "L2", L3);

    let overlay = agent
        .overlay_type_label(L3)
        .expect("L3 overlay title type is painted");
    assert_type_contains_layer(&overlay, "L3", "L2", L3);
}

/// L2 coordinator rows and the L2 view title are labeled L2.
#[test]
fn l2_rows_and_l2_view_title_are_labeled_l2() {
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(L1));
    agent
        .subagent_sessions
        .insert(L2.to_string(), info_at(L2, L1, 1, "coordinator", None));
    agent.refresh_subagents_list_from_live_host_tasks();

    let dock_label = agent
        .dock_type_label(L2)
        .expect("L2 dock type_label is painted");
    assert_type_contains_layer(&dock_label, "L2", "L3", L2);

    let pane_label = agent
        .tasks
        .listed_agent_type_label(L2)
        .expect("L2 tasks type_label is painted");
    assert_type_contains_layer(pane_label, "L2", "L3", L2);

    let title = agent
        .overlay_type_label(L2)
        .expect("L2 overlay title type is painted");
    assert_type_contains_layer(&title, "L2", "L3", L2);
}

/// An L3 whose spawn named L1 as parent_session_id still lists under its L2.
#[test]
fn resumed_l3_spawned_with_l1_parent_is_listed_under_its_l2() {
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(L1));
    agent
        .subagent_sessions
        .insert(L2.to_string(), info_at(L2, L1, 1, "coordinator", None));
    // Spawn named L1 as parent (overlay closed / resume path). Product must
    // still attach the L3 under its L2 for listing.
    insert_spawn_named_parent(&mut agent, L3, L1, "implementer");

    let l1_listed = l1_subagent_list_sids(&agent);
    assert_eq!(
        l1_listed,
        vec![L2.to_string()],
        "L1 must still list only the L2; L3 spawned with L1 parent must not leak onto L1"
    );

    let under_l2 = l2_child_sids(&agent, L2);
    assert!(
        under_l2.contains(&L3.to_string()),
        "L3 {L3} with named L1 parent must still list under L2 {L2}; under_l2={under_l2:?}"
    );
    let rec = agent.subagent_sessions.get(L3).expect("L3 record stored");
    assert_eq!(
        rec.attempt.depth,
        Some(2),
        "resumed L3 must store depth 2 even if spawn named L1 as parent"
    );
    assert_eq!(
        rec.attempt.parent_session_id.as_deref(),
        Some(L2),
        "resumed L3 parent_session_id must be the L2, not L1"
    );
}

/// [↗] on an L3 row in the L2 dock opens that L3. Views live on L1.
#[test]
fn l2_view_arrow_opens_its_l3_children() {
    let mut l1 = make_agent();
    l1.session.session_id = Some(acp::SessionId::new(L1));
    let mut l2_view = make_agent();
    l2_view.session.session_id = Some(acp::SessionId::new(L2));
    l2_view.session.state = crate::app::agent::AgentState::TurnRunning;
    l1.subagent_sessions
        .insert(L2.to_string(), info_at(L2, L1, 1, "coordinator", None));
    l1.insert_subagent_view(
        L2.to_string(),
        Box::new(l2_view),
        ChildLink::l2_coordinator(acp::SessionId::new(L1)),
    );
    let mut l3_view = make_agent();
    l3_view.session.session_id = Some(acp::SessionId::new(L3));
    l1.subagent_sessions
        .insert(L3.to_string(), info_at(L3, L2, 2, "implementer", None));
    l1.insert_test_child(L3.to_string(), Box::new(l3_view));

    // L2 overlay is open; the L3 row's [↗] / list control opens that L3.
    l1.open_subagent_fullscreen(L2.to_string());
    assert!(
        l1.open_running_l3_from_list(L2),
        "L2-view [↗] / list control must open the running L3"
    );
    assert_eq!(
        l1.active_subagent.as_deref(),
        Some(L3),
        "L2-view [↗] must open the L3, not the L2 overlay again"
    );
    assert_eq!(
        l1.overlay_return_sid.as_deref(),
        Some(L2),
        "opening the L3 from the L2 overlay must remember the L2"
    );
    assert!(
        l1.subagent_views.contains_key(L3),
        "L3 views live on L1 subagent_views, not as a nested L2 overlay"
    );
}

/// GitHub issue 308. The shell now names the L2 as parent_session_id when an
/// L2 spawns a child. With the L2 overlay closed, that spawn must store
/// depth 2 and the L2 as parent, so `bus subagents` lists it as L3 under
/// the L2 instead of L2 under L1.
#[test]
fn an_l2_child_named_by_its_l2_lists_as_l3_under_that_l2_with_the_overlay_closed() {
    let mut sessions = std::collections::HashMap::new();
    sessions.insert(L2.to_string(), info_at(L2, L1, 1, "coordinator", None));

    let (depth, parent) = spawn_depth_and_parent(&sessions, L2, None);

    assert_eq!(depth, Some(2), "an L2's child is stored at depth 2");
    assert_eq!(parent, L2, "an L2's child keeps the L2 as its parent");
    assert_eq!(
        xai_grok_shell::session_bus::descendant_layer(depth),
        "L3",
        "the bus row layer for an L2's child is L3"
    );
}
