//! Quit after turn complete must emit idle before session_end.
use super::{apply_effects_for_ingest_tests, ingest_look_if_changed, look_state_from_agent};
use crate::app::actions::Action;
use crate::app::agent::AgentState;
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::tests::test_app;
use agent_client_protocol::v1::schema as acp;
use serde_json::Value;
use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};

fn unique_session_id() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("quit-idle-{}", N.fetch_add(1, Ordering::Relaxed))
}

#[test]
fn quit_right_after_turn_complete_emits_idle_before_session_end() {
    let grok_home = tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("temp grok home");
    fs::write(
        grok_home.path().join("config.toml"),
        "[bus]\ningest_host = \"example-host\"\ningest_command = \"example-ingest-command\"\n",
    )
    .expect("write bus ingest config");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());

    let session_id = unique_session_id();
    let mut app = test_app();
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(session_id));
    agent.session.state = AgentState::TurnRunning;
    agent.session.current_prompt_id = Some("turn-1".into());
    let thinking = look_state_from_agent(&agent);
    assert_eq!(thinking.state, "thinking");
    ingest_look_if_changed(&agent, &thinking);

    if let Some(id) = agent.session.current_prompt_id.take() {
        agent.session.last_prompt_id = Some(id);
    }
    agent.session.state = AgentState::Idle;
    assert!(agent.session.current_prompt_id.is_none());

    let agent_id = agent.session.id;
    app.agents.insert(agent_id, agent);

    let effects = crate::app::dispatch::dispatch(Action::QuitConfirmed, &mut app);
    apply_effects_for_ingest_tests(&mut app, effects);

    let outbox = xai_grok_shell::session_bus::ingest_dir(grok_home.path()).join("outbox.jsonl");
    let text = fs::read_to_string(&outbox).unwrap_or_default();
    let events: Vec<Value> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("outbox jsonl"))
        .collect();
    let names: Vec<&str> = events
        .iter()
        .filter_map(|event| event.get("event").and_then(Value::as_str))
        .collect();
    let idle_at = names.iter().position(|event| *event == "idle");
    let end_at = names.iter().position(|event| *event == "session_end");
    match (idle_at, end_at) {
        (Some(idle), Some(end)) => {
            assert!(
                idle < end,
                "outbox must have idle before session_end, got {names:?}"
            );
        }
        _ => panic!("outbox must have idle and session_end, got {names:?}"),
    }
    let session_end = events
        .iter()
        .find(|event| event.get("event").and_then(Value::as_str) == Some("session_end"))
        .expect("session_end line");
    assert_eq!(
        session_end.get("state").and_then(Value::as_str),
        Some("idle"),
        "session_end state must be idle, got {session_end}"
    );
}
