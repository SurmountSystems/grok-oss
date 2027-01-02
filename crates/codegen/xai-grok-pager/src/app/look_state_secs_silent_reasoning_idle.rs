//! `bus look` `state_secs` must tick through the 180s silent-reasoning idle window.

use super::{
    BindRequest, LISTENERS, SessionLayer, bind_session_socket, last_presented_buffer_for,
    last_presented_store_blocked, look_state_from_agent, publish_last_presented_from_app,
    publish_live_sessions, test_eager_png_encode_count, unbind_live_session,
};
use crate::acp::meta::NotificationMeta;
use crate::acp::tracker::TurnActivity;
use crate::app::agent::{AgentId, AgentState};
use crate::app::agent_view::AgentView;
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::ActiveView;
use crate::app::app_view::AppView;
use crate::app::app_view::tests::test_app;
use crate::app::event_loop::schedule_tick;
use agent_client_protocol::v1::schema as acp;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::set_session_connected_client;

fn instant_ago(secs: u64) -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(secs))
        .expect("instant")
}

fn elapsed_near(actual: u64, started: Instant) {
    let expected = started.elapsed().as_secs();
    assert!(
        actual.abs_diff(expected) <= 2,
        "state_secs {actual} is not within 2s of {expected}"
    );
}

fn thinking_agent(session_id: &str) -> AgentView {
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(session_id));
    agent.session.state = AgentState::TurnRunning;
    agent
}

fn thought_chunk(text: &str) -> acp::SessionUpdate {
    acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
        acp::TextContent::new(text.to_string()),
    )))
}

fn apply_partial_streamed_reasoning(agent: &mut AgentView) {
    agent.session.handle_update(
        thought_chunk("partial streamed reasoning then silence"),
        &NotificationMeta::default(),
        &mut agent.scrollback,
    );
}

fn look_at_injected_thinking_clock(
    agent: &mut AgentView,
    elapsed_secs: u64,
) -> (
    xai_grok_shell::session_bus::listen::SessionLookState,
    Instant,
) {
    let started = instant_ago(elapsed_secs);
    agent.turn_started_at = Some(started);
    agent.activity_started_at = Some(started);
    (look_state_from_agent(agent), started)
}

/// After look state becomes `thinking` (retrying -> thinking, and after a
/// partial streamed reasoning chunk with no further chunks), `state_secs` must
/// track elapsed time in that state across the full 180s silent-reasoning idle
/// window (`SILENT_REASONING_IDLE`). Reporting `0` throughout a multi-minute
/// stall is the fail. Injected Instant. Do not sleep 180s.
#[test]
fn look_state_secs_advances_during_thinking_through_silent_reasoning_idle_window() {
    let silent = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    assert_eq!(
        silent, 180,
        "SILENT_REASONING_IDLE must stay the 180s mid-stream idle window"
    );

    let mut agent = thinking_agent("silent-idle");
    agent
        .session
        .set_retry_activity(Some(TurnActivity::Retrying {
            attempt: 2,
            max_retries: 5,
            reason: "idle_timeout after streamed output".into(),
            error_type: Some("idle_timeout".into()),
        }));
    apply_partial_streamed_reasoning(&mut agent);
    assert!(
        matches!(
            agent.session.turn_activity(),
            Some(TurnActivity::Thinking) | None
        ),
        "retrying -> thinking after a partial streamed reasoning chunk must leave look able to report thinking; got {:?}",
        agent.session.turn_activity()
    );

    let mut prev_secs = 0_u64;
    for elapsed in [0_u64, 60, 120, silent] {
        let (look, started) = look_at_injected_thinking_clock(&mut agent, elapsed);
        assert_eq!(
            look.state, "thinking",
            "look must stay thinking through the {elapsed}s silent-reasoning idle stall with no further chunks"
        );
        if elapsed > 0 {
            assert!(
                look.state_secs > 0,
                "state_secs must not stay 0 through the {elapsed}s silent-reasoning idle stall; got {}",
                look.state_secs
            );
            assert!(
                look.state_secs >= prev_secs,
                "state_secs must not rewind during the stall; prev {prev_secs} now {}",
                look.state_secs
            );
        }
        elapsed_near(look.state_secs, started);
        prev_secs = look.state_secs;
    }
    assert!(
        prev_secs > 0,
        "state_secs must not report 0 throughout the {silent}s silent-reasoning idle window"
    );
}

fn short_temp(expect: &'static str) -> TempDir {
    tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect(expect)
}

fn unique_session_id(tag: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "e{:.6}-{}-{:x}",
        tag,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

struct ArmedListen {
    app: AppView,
    session_id: String,
    agent_id: AgentId,
    xdg: TempDir,
}

impl Drop for ArmedListen {
    fn drop(&mut self) {
        unbind_live_session(&self.session_id);
    }
}

fn arm_listen(tag: &str) -> ArmedListen {
    let xdg = short_temp("xdg temp");
    let session_id = unique_session_id(tag);
    let listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg.path(),
        session_id: &session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1 bus socket");
    set_session_connected_client(&session_id, "e2e").expect("LiveMeta connected_client");
    LISTENERS.with(|cell| {
        cell.borrow_mut().insert(session_id.clone(), listener);
    });
    let mut app = test_app();
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(session_id.clone()));
    let agent_id = agent.session.id;
    agent
        .bus_arm
        .connect(&session_id, "e2e", true)
        .expect("arm chip");
    agent.bus_arm.clear_last_activity();
    app.agents.insert(agent_id, agent);
    ArmedListen {
        app,
        session_id,
        agent_id,
        xdg,
    }
}

fn paint_buffer(line0: &str) -> Buffer {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 32, 3));
    buffer.set_string(0, 0, line0, Style::default());
    buffer
}

fn stored_rows_contain(buffer: &Buffer, needle: &str) -> bool {
    crate::app::bus_screen::viewport_from_buffer_inner(buffer, false, false)
        .rows
        .iter()
        .any(|row| row.contains(needle))
}

/// Event-loop animation ticks call `publish_live_sessions` and may paint.
/// Silent thinking (no new chunks) must not arm a hot last-presented refresh
/// or eager PNG. Isolated Preview leftover stays leftover.
#[test]
fn pager_tick_during_silent_thinking_does_not_force_hot_last_presented_refresh_without_new_chunks()
{
    let mut armed = arm_listen("silent-tick");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", armed.xdg.path());
    {
        let agent = armed.app.agents.get_mut(&armed.agent_id).expect("agent");
        agent.session.state = AgentState::TurnRunning;
        apply_partial_streamed_reasoning(agent);
        let started = instant_ago(xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs());
        agent.turn_started_at = Some(started);
        agent.activity_started_at = Some(started);
    }

    let first = paint_buffer("SILENT_THINKING_FIRST");
    assert!(
        !last_presented_store_blocked(&armed.app),
        "first-missing viewport must still store while thinking"
    );
    publish_last_presented_from_app(&armed.app, &first);
    assert!(
        last_presented_store_blocked(&armed.app),
        "later paints stay blocked after the first thinking viewport"
    );
    assert_eq!(
        test_eager_png_encode_count(&armed.session_id),
        0,
        "first store must not eager-encode PNG"
    );

    let hot = paint_buffer("HOT_TICK_PAINT");
    for _ in 0..5 {
        publish_live_sessions(&armed.app);
        assert!(
            !super::any_live_session_last_presented_refresh(&armed.app),
            "a pager tick with no new chunks must not request last_presented refresh"
        );
        if !last_presented_store_blocked(&armed.app) {
            publish_last_presented_from_app(&armed.app, &hot);
        }
    }

    assert!(
        last_presented_store_blocked(&armed.app),
        "silent-thinking pager ticks must not unblock last_presented without new chunks"
    );
    let stored = last_presented_buffer_for(&armed.session_id)
        .expect("first thinking viewport must stay stored");
    assert!(
        stored_rows_contain(&stored, "SILENT_THINKING_FIRST"),
        "silent-thinking ticks must keep the first stored viewport"
    );
    assert!(
        !stored_rows_contain(&stored, "HOT_TICK_PAINT"),
        "silent-thinking ticks must not hot-refresh last_presented"
    );
    assert_eq!(
        test_eager_png_encode_count(&armed.session_id),
        0,
        "silent-thinking ticks must not eager-encode PNG"
    );

    armed.app.active_view = ActiveView::Agent(armed.agent_id);
    let fast = Duration::from_millis(33);
    let mut tick_at = None;
    schedule_tick(&mut tick_at, &armed.app, fast);
    match tick_at {
        None => {}
        Some(at) => {
            let wait = at.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                wait > fast,
                "silent thinking with no new chunks must not arm the 30fps animation tick; wait={wait:?}"
            );
        }
    }
}
