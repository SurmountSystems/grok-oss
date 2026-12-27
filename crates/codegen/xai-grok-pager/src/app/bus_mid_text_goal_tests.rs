use super::*;
use crate::app::app_view::tests::test_app_with_agent;

const BODY: &str = "Continue the Wave 1 plan revision.\n\n2. The test must fail because mid-turn /goal clear is only queued.\n3. Keep the four streams.";

fn app_with_goal() -> AppView {
    let mut app = test_app_with_agent();
    let agent = mut_agent(&mut app).unwrap();
    let models = agent.session.models.clone();
    agent.prompt.sync_acp_commands(
        &[agent_client_protocol::v1::schema::AvailableCommand::new(
            "goal",
            "Set, manage, or check an autonomous goal",
        )],
        None,
        &models,
    );
    app
}

fn sent(app: &AppView) -> Vec<(String, String)> {
    app.pending_effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::SendPrompt {
                text, prompt_id, ..
            } => Some((text.clone(), prompt_id.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn bus_mid_text_goal_sends_once_with_the_real_prompt_id() {
    for origin in ["elephant-key", "eyes-key"] {
        let mut app = app_with_goal();
        assert!(drain_type(&mut app, BODY).0);
        drain_key(&mut app, "enter", origin, "sess");

        let sends = sent(&app);
        assert_eq!(
            sends.len(),
            1,
            "{origin}: bus Enter must send the message to the shell, effects: {:?}",
            app.pending_effects
        );
        assert_eq!(sends[0].0, BODY);
        let agent = app.active_agent().unwrap();
        assert_eq!(
            agent.session.current_prompt_id.as_deref(),
            Some(sends[0].1.as_str()),
            "{origin}: the local turn must use the id sent to the shell"
        );
        assert!(
            agent.prompt.text().is_empty(),
            "{origin}: composer must clear"
        );
        assert!(agent.toast.is_none(), "{origin}: no confirmation toast");
        assert!(agent.session.pending_prompts.is_empty());
    }
}

#[test]
fn bus_leading_goal_still_sends_the_goal_command() {
    let mut app = app_with_goal();
    drain_type(&mut app, "/goal write the plan");
    drain_key(&mut app, "enter", "elephant-key", "sess");
    let sends = sent(&app);
    assert_eq!(sends.len(), 1, "{:?}", app.pending_effects);
    assert_eq!(sends[0].0, "/goal write the plan");
}
