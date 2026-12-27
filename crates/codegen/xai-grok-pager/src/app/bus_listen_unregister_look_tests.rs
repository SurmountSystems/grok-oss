//! Unregister session_end must prefer live look state over saved INGEST_CTX.

use super::{apply_effects_for_ingest_tests, ingest_look_if_changed, look_state_from_agent};
use crate::app::actions::Effect;
use crate::app::agent::AgentState;
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::tests::test_app;
use agent_client_protocol::v1::schema as acp;
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

fn unique_session(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("unreg{tag}{}", N.fetch_add(1, Ordering::Relaxed))
}

fn write_ingest_config(grok_home: &Path) {
    std::fs::write(
        grok_home.join("config.toml"),
        "[bus]\ningest_host = \"example-host\"\ningest_command = \"example-ingest-command\"\n",
    )
    .expect("write config.toml");
}

fn session_end_state(grok_home: &Path, session_id: &str) -> Option<String> {
    let path = xai_grok_shell::session_bus::ingest_dir(grok_home).join("outbox.jsonl");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    text.lines().rev().find_map(|line| {
        let v: Value = serde_json::from_str(line).ok()?;
        if v.get("event")?.as_str()? != "session_end" {
            return None;
        }
        if v.get("session_id")?.as_str()? != session_id {
            return None;
        }
        v.get("state")?.as_str().map(str::to_owned)
    })
}

#[serial_test::serial(GROK_HOME)]
#[test]
fn unregister_session_end_reports_live_look_state_not_saved_thinking() {
    let home = tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    write_ingest_config(home.path());

    let live_sid = unique_session("live");
    let mut app = test_app();
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(live_sid.clone()));
    agent.session.state = AgentState::TurnRunning;
    let thinking = look_state_from_agent(&agent);
    assert_eq!(thinking.state, "thinking");
    ingest_look_if_changed(&agent, &thinking);
    agent.session.state = AgentState::Idle;
    assert_eq!(look_state_from_agent(&agent).state, "idle");
    app.agents.insert(agent.session.id, agent);
    apply_effects_for_ingest_tests(
        &mut app,
        vec![Effect::UnregisterActiveSession {
            session_id: acp::SessionId::new(live_sid.clone()),
        }],
    );
    let live_state = session_end_state(home.path(), &live_sid);
    assert!(
        live_state.is_some(),
        "session_end must be queued in outbox.jsonl for live idle agent"
    );
    assert_eq!(
        live_state.as_deref(),
        Some("idle"),
        "session_end state must be live idle, not saved thinking"
    );

    let gone_sid = unique_session("gone");
    let mut thinking_agent = make_agent();
    thinking_agent.session.session_id = Some(acp::SessionId::new(gone_sid.clone()));
    thinking_agent.session.state = AgentState::TurnRunning;
    let thinking = look_state_from_agent(&thinking_agent);
    assert_eq!(thinking.state, "thinking");
    ingest_look_if_changed(&thinking_agent, &thinking);
    let mut empty = test_app();
    apply_effects_for_ingest_tests(
        &mut empty,
        vec![Effect::UnregisterActiveSession {
            session_id: acp::SessionId::new(gone_sid.clone()),
        }],
    );
    let gone_state = session_end_state(home.path(), &gone_sid);
    assert!(
        gone_state.is_some(),
        "session_end must be queued in outbox.jsonl when no live agent matches"
    );
    assert_eq!(
        gone_state.as_deref(),
        Some("thinking"),
        "session_end with no matching live agent uses INGEST_CTX thinking"
    );
}
