//! Queued `/compact` cannot interject. Send now must not be offered for it.

use crate::app::agent_view::AgentView;
use crate::app::agent_view::test_fixtures;
use crate::app::app_view::InputOutcome;

fn running_view() -> AgentView {
    let mut view = test_fixtures::make_running_agent();
    view.front_message_committed = true;
    view
}

#[test]
fn send_now_is_not_offered_for_an_action_that_cannot_run() {
    let mut view = running_view();
    test_fixtures::simulate_subagent_wait(&mut view);
    view.subagent_sessions.insert(
        "child-1".into(),
        test_fixtures::running_subagent_info("child"),
    );
    let id = view.session.enqueue_command("/compact".into());
    view.sync_queue_pane();
    assert_eq!(
        view.queue_row_prompt_like(id),
        Some(false),
        "queued /compact is not a prompt-like interject"
    );
    assert!(
        !view.held_queue_top_sendable(),
        "Send now must not be offered for queued /compact"
    );
    let outcome = view.force_interject_queue_row(id);
    assert!(
        matches!(outcome, InputOutcome::Unchanged),
        "Send now must not be offered for an action that cannot run"
    );
}
