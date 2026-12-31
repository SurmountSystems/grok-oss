//! `apply_act` cancel: empty text is the L1 turn; any other text is a named child session id.
use super::*;
use crate::app::agent::AgentState;
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::subagent::SubagentInfo;

fn named_child(child_session_id: &str, subagent_id: &str) -> SubagentInfo {
    let mut info = crate::app::agent_view::test_fixtures::running_subagent_info(child_session_id);
    info.subagent_id = subagent_id.into();
    info
}

fn cancel_act(text: &str) -> PendingAct {
    PendingAct {
        method: "cancel".into(),
        text: text.to_owned(),
        client: "elephant".into(),
        origin_id: "cancel-named-child".into(),
    }
}

fn app_with_two_named_children() -> crate::app::app_view::AppView {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    let agent = app.agents.get_mut(&id).expect("agent");
    agent.session.state = AgentState::TurnRunning;
    agent.session.current_prompt_id = Some("pid-cancel".into());
    agent.cancel_subagents_preference = Some(true);
    agent
        .subagent_sessions
        .insert("child-l2-1".into(), named_child("child-l2-1", "sub-1"));
    agent
        .subagent_sessions
        .insert("child-l2-2".into(), named_child("child-l2-2", "sub-2"));
    app
}

fn kill_subagent_ids(app: &crate::app::app_view::AppView) -> Vec<&str> {
    app.pending_effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::KillSubagent { subagent_id, .. } => Some(subagent_id.as_str()),
            _ => None,
        })
        .collect()
}

fn has_cancel_turn(app: &crate::app::app_view::AppView) -> bool {
    app.pending_effects
        .iter()
        .any(|effect| matches!(effect, Effect::CancelTurn { .. }))
}

/// Named-child cancel uses `act.text` as `child_session_id`. Empty text is the L1 turn.
/// Whitespace is not empty (`is_empty()`, no trim).
#[test]
fn apply_act_cancel_uses_act_text_as_named_child_session_id() {
    let id = AgentId(0);
    let mut app = app_with_two_named_children();
    let (applied, effect) = apply_act(&mut app, id, "test-session", &cancel_act("child-l2-1"));
    assert!(applied, "named-child cancel must apply");
    assert_eq!(
        effect, "turn_cancelled",
        "success effect stays turn_cancelled"
    );
    let killed = kill_subagent_ids(&app);
    assert_eq!(
        killed,
        vec!["sub-1"],
        "cancel text child-l2-1 must KillSubagent sub-1, got {:?}",
        app.pending_effects
    );
    let second = app
        .agents
        .get(&id)
        .expect("agent")
        .subagent_sessions
        .get("child-l2-2")
        .expect("second child");
    assert!(
        !second.attempt.pending_kill,
        "the second child must not be cancelled"
    );
    assert!(
        !killed.contains(&"sub-2"),
        "must not KillSubagent sub-2, got {:?}",
        app.pending_effects
    );

    let mut app = app_with_two_named_children();
    let empty = cancel_act("");
    assert!(
        empty.text.is_empty(),
        "empty cancel text is is_empty(), not trim"
    );
    let (applied, effect) = apply_act(&mut app, id, "test-session", &empty);
    assert!(applied, "empty cancel must apply as L1 CancelTurn");
    assert_eq!(effect, "turn_cancelled");
    assert!(
        has_cancel_turn(&app),
        "empty text still dispatches CancelTurn (L1), got {:?}",
        app.pending_effects
    );
    assert!(
        kill_subagent_ids(&app).is_empty(),
        "empty text must not push KillSubagent, got {:?}",
        app.pending_effects
    );

    let mut app = app_with_two_named_children();
    let whitespace = cancel_act(" ");
    assert!(
        !whitespace.text.is_empty(),
        "whitespace-only text is not empty"
    );
    let _ = apply_act(&mut app, id, "test-session", &whitespace);
    assert!(
        !has_cancel_turn(&app),
        "whitespace-only text must not be treated as empty L1 CancelTurn, got {:?}",
        app.pending_effects
    );
    assert!(
        kill_subagent_ids(&app).is_empty(),
        "whitespace-only text must not KillSubagent, got {:?}",
        app.pending_effects
    );
}
