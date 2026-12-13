//! When Goal status is Done, stop live goal-role nested rows.

use super::*;

const GOAL_ACHIEVEMENT_SKEPTIC: &str = "goal achievement skeptic";
const GOAL_SUMMARIZER: &str = "goal summarizer";

fn is_goal_role_stop_description(description: &str) -> bool {
    description == GOAL_ACHIEVEMENT_SKEPTIC || description == GOAL_SUMMARIZER
}

/// Goal Complete (`[Goal: Done]`) must not leave skeptic or summarizer rows
/// painted live or Responding with a running timer.
pub(super) fn stop_live_goal_role_nested_rows(agent: &mut AgentView, is_replay: bool) {
    let child_ids: Vec<String> = agent
        .subagent_sessions
        .iter()
        .filter(|(_, info)| {
            info.is_running() && is_goal_role_stop_description(info.description.as_ref())
        })
        .map(|(id, _)| id.clone())
        .collect();
    for child_id in child_ids {
        stop_one_live_goal_role_row(agent, &child_id, is_replay);
    }
}

/// A `goal summarizer` or `goal achievement skeptic` spawned after the chip is
/// already `[Goal: Done]` must not remain Responding with a climbing timer.
pub(super) fn stop_goal_role_row_if_goal_already_complete(
    agent: &mut AgentView,
    child_session_id: &str,
    is_replay: bool,
) {
    let goal_complete = agent
        .goal_state
        .as_ref()
        .is_some_and(|goal| goal.status == crate::app::agent::GoalDisplayStatus::Complete);
    if !goal_complete {
        return;
    }
    let should_stop = agent
        .subagent_sessions
        .get(child_session_id)
        .is_some_and(|info| {
            info.is_running() && is_goal_role_stop_description(info.description.as_ref())
        });
    if should_stop {
        stop_one_live_goal_role_row(agent, child_session_id, is_replay);
    }
}

fn stop_one_live_goal_role_row(agent: &mut AgentView, child_session_id: &str, is_replay: bool) {
    let duration_ms = agent
        .subagent_sessions
        .get(child_session_id)
        .map(|info| info.elapsed().as_millis() as u64)
        .unwrap_or(0);
    if let Some(info) = agent.subagent_sessions.get_mut(child_session_id) {
        crate::app::subagent::apply_host_exit(info, "cancelled", Some(duration_ms));
    }
    crate::app::subagent::idle_finished_nested_overlay(agent, child_session_id);
    if !agent.session.loading_replay && !is_replay {
        agent.persist_nested_occupancy_to_disk();
    }
}
