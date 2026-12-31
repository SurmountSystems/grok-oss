//! Paint with a bound bus listener stores the presented Buffer and text rows.
//! PNG encode and OCR must wait until a client requests a screenshot.

use super::{
    BindRequest, LISTENERS, SessionLayer, bind_session_socket, has_bound_listeners,
    last_presented_buffer_for, last_presented_store_blocked, publish_last_presented_from_app,
    unbind_live_session,
};
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::AppView;
use crate::app::app_view::tests::test_app;
use agent_client_protocol::v1::schema as acp;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::set_session_connected_client;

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
        xdg,
    }
}

fn presented_paint_buffer() -> ratatui::buffer::Buffer {
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 24, 3));
    buffer.set_string(0, 0, "HB13_NO_EAGER_PNG", ratatui::style::Style::default());
    buffer.set_string(0, 1, "Isolated Preview", ratatui::style::Style::default());
    buffer
}

fn stored_rows_contain(buffer: &ratatui::buffer::Buffer, needle: &str) -> bool {
    crate::app::bus_screen::viewport_from_buffer_inner(buffer, false, false)
        .rows
        .iter()
        .any(|row| row.contains(needle))
}

fn paint_with_bound_listener(tag: &str) -> (ArmedListen, ratatui::buffer::Buffer) {
    let armed = arm_listen(tag);
    assert!(
        has_bound_listeners(),
        "this contract is paint with a bound bus listener"
    );
    assert!(
        !last_presented_store_blocked(&armed.app),
        "idle paint must store the presented Buffer"
    );
    assert!(
        super::test_wait_screen_encode_idle(Duration::from_secs(5)),
        "bus-screen-encode must be idle before this paint so the contract is not masked"
    );
    assert_eq!(
        super::test_eager_png_encode_count(&armed.session_id),
        0,
        "no PNG encode for this session before paint"
    );
    assert_eq!(
        super::test_eager_ocr_run_count(&armed.session_id),
        0,
        "no OCR for this session before paint"
    );
    let buffer = presented_paint_buffer();
    publish_last_presented_from_app(&armed.app, &buffer);
    let idle = super::test_wait_screen_encode_idle(Duration::from_secs(30));
    assert!(
        idle,
        "paint with a bound listener must not leave bus-screen-encode running when no screenshot was requested; session {}",
        armed.session_id
    );
    (armed, buffer)
}

fn assert_lightweight_store(armed: &ArmedListen, painted: &ratatui::buffer::Buffer) {
    let stored = last_presented_buffer_for(&armed.session_id)
        .expect("on redraw grok-oss must keep storing the lightweight presented ratatui Buffer");
    assert_eq!(stored.area, painted.area);
    assert!(
        stored_rows_contain(&stored, "HB13_NO_EAGER_PNG"),
        "stored Buffer must keep the presented text rows"
    );
    let reply =
        xai_grok_shell::session_bus::listen::send_screen(armed.xdg.path(), &armed.session_id)
            .expect("text rows stay available without a screenshot request");
    let joined = reply.rows.join("\n");
    assert!(
        joined.contains("HB13_NO_EAGER_PNG"),
        "bus screen rows must come from the painted Buffer, got {joined:?}"
    );
}

fn request_screenshot_png(xdg: &Path, session_id: &str) -> PathBuf {
    let path = PathBuf::from("/tmp").join(format!("e{session_id}.png"));
    let _ = std::fs::remove_file(&path);
    let request = xai_grok_shell::session_bus::screen::ScreenRequest {
        ansi: false,
        png: Some(path.clone()),
        subagent: None,
        ocr: false,
    };
    xai_grok_shell::session_bus::listen::send_screen_request(xdg, session_id, &request)
        .expect("screenshot request after paint must still write a PNG");
    path
}

#[serial_test::serial(bus_screen_encode)]
#[test]
fn bus_listen_does_not_png_encode_on_paint_with_bound_listener_until_screenshot_requested() {
    let (armed, buffer) = paint_with_bound_listener("no-eager-png");
    let png = super::test_eager_png_encode_count(&armed.session_id);
    let ocr = super::test_eager_ocr_run_count(&armed.session_id);
    assert_eq!(
        png, 0,
        "on redraw with a bound bus listener, grok-oss must not encode a PNG until a client requests a screenshot (png_encodes={png}, ocr_runs={ocr})"
    );
    assert_eq!(
        ocr, 0,
        "paint must not run eager OCR merely because a listener is bound (ocr_runs={ocr})"
    );
    assert_lightweight_store(&armed, &buffer);
    let path = request_screenshot_png(armed.xdg.path(), &armed.session_id);
    let written = std::fs::read(&path).expect("screenshot request writes PNG bytes");
    assert!(
        written.starts_with(xai_grok_pager_render::tui_screenshot::PNG_MAGIC),
        "PNG happens on demand when a client requests a screenshot"
    );
    let _ = std::fs::remove_file(&path);
}

#[serial_test::serial(bus_screen_encode)]
#[test]
fn bus_listen_does_not_run_ocr_on_paint_with_bound_listener() {
    let (armed, buffer) = paint_with_bound_listener("no-eager-ocr");
    let ocr = super::test_eager_ocr_run_count(&armed.session_id);
    let png = super::test_eager_png_encode_count(&armed.session_id);
    assert_eq!(
        ocr, 0,
        "OCR is not run on every paint merely because a listener is bound (ocr_runs={ocr}, png_encodes={png})"
    );
    assert_lightweight_store(&armed, &buffer);
}
