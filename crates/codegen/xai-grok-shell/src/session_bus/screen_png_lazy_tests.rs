//! Lazy PNG encode: only when a bus client requests a screenshot, cached by
//! buffer generation (hash of the presented grid). Named contracts for GitHub #374.

use super::{
    PNG_MAGIC, ScreenRequest, ScreenViewport, encode_viewport_as_png, viewport_buffer_generation,
};
use crate::session_bus::listen::{
    BindRequest, SessionLayer, bind_session_socket, send_screen, send_screen_request,
    session_png_encode_count, set_session_screen_viewport, set_stored_tui_png_encoder,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Bind temp path is `$XDG_RUNTIME_DIR/grok-oss/{session_id}.sock.{pid}.tmp`.
/// Linux `sockaddr_un.sun_path` is 108 bytes; the path must be shorter than
/// SUN_LEN. Pin under `/tmp` with prefix `e` so a long `$TMPDIR` cannot
/// overflow that. `/tmp/e` + 6 rand bytes = `/tmp/eXXXXXX` (12 bytes).
fn unique_dir() -> PathBuf {
    let dir = match tempfile::Builder::new().prefix("e").tempdir_in("/tmp") {
        Ok(dir) => dir,
        Err(_) => tempfile::Builder::new()
            .prefix("e")
            .tempdir()
            .expect("short xdg"),
    };
    dir.keep()
}

/// Short ids only. pid + nanos overflowed Unix `SUN_LEN` on
/// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock.{pid}.tmp`. Truncated tag +
/// pid + hex counter: no nanosecond paths.
fn unique_session(tag: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "e{:.6}-{}-{:x}",
        tag,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn grid(text: &str) -> ScreenViewport {
    ScreenViewport {
        width: 32,
        height: 1,
        rows: vec![text.into()],
        ansi: None,
        png_bytes: None,
        ocr: None,
    }
}

fn png_of(text: &str) -> Vec<u8> {
    let bytes = encode_viewport_as_png(&grid(text)).expect("encode distinct png");
    assert!(
        bytes.starts_with(PNG_MAGIC),
        "fixture PNG must start with PNG_MAGIC"
    );
    bytes
}

fn stored_tui_pngs() -> &'static Mutex<HashMap<String, Vec<u8>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn test_tui_encoder(session_id: &str, _viewport: &ScreenViewport) -> Option<Vec<u8>> {
    stored_tui_pngs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .cloned()
}

fn install_tui_png(session_id: &str, png: Vec<u8>) {
    set_stored_tui_png_encoder(test_tui_encoder);
    stored_tui_pngs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id.to_owned(), png);
}

fn bind_l1(session_id: &str) -> (PathBuf, crate::session_bus::listen::SessionListener) {
    let xdg = unique_dir();
    let listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: &xdg,
        session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1 bus socket");
    (xdg, listener)
}

fn request_png(xdg: &Path, session_id: &str) -> (PathBuf, Vec<u8>) {
    let path = std::env::temp_dir().join(format!("lzpng-{session_id}.png"));
    let _ = std::fs::remove_file(&path);
    let request = ScreenRequest {
        ansi: false,
        png: Some(path.clone()),
        subagent: None,
        ocr: false,
    };
    send_screen_request(xdg, session_id, &request).expect("screenshot request writes PNG");
    let bytes = std::fs::read(&path).expect("read screenshot PNG");
    (path, bytes)
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_png_returns_exact_latest_presented_frame() {
    let session_id = unique_session("latest");
    let (xdg, _listener) = bind_l1(&session_id);
    let stale_png = png_of("STALE_TUI_BUFFER");
    let latest_tui_png = png_of("LATEST_TUI_BUFFER");
    let mut old = grid("old-frame");
    old.png_bytes = Some(stale_png.clone());
    let latest = grid("latest-frame");
    assert_ne!(
        viewport_buffer_generation(&old),
        viewport_buffer_generation(&latest),
        "the two presented frames must be distinct buffer generations"
    );
    let rows_fallback = encode_viewport_as_png(&latest).expect("rows fallback of latest");
    assert_ne!(
        latest_tui_png, rows_fallback,
        "stored TUI buffer PNG (encode_ratatui_buffer_as_png stand-in) must not be the rows fallback"
    );
    assert_ne!(latest_tui_png, stale_png);

    install_tui_png(&session_id, latest_tui_png.clone());
    set_session_screen_viewport(&session_id, old);
    set_session_screen_viewport(&session_id, latest);
    assert_eq!(
        session_png_encode_count(&session_id),
        0,
        "set_session_screen_viewport must not encode PNG; paint stays off the encode path"
    );

    let (path, written) = request_png(&xdg, &session_id);
    let _ = std::fs::remove_file(&path);
    assert_eq!(
        written, latest_tui_png,
        "bus screen --png must write encode_ratatui_buffer_as_png of the latest presented frame, not a previous frame or encode_viewport_rows_as_png"
    );
    assert_ne!(
        written, stale_png,
        "set_session_screen_viewport must not carry a stale PNG onto a newer grid"
    );
    assert_ne!(
        written, rows_fallback,
        "stored TUI buffer must use encode_ratatui_buffer_as_png, not encode_viewport_rows_as_png"
    );
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_png_cache_reused_for_same_buffer_generation() {
    let session_id = unique_session("cache");
    let (xdg, _listener) = bind_l1(&session_id);
    let tui_png = png_of("CACHED_TUI_BUFFER");
    let viewport = grid("same-generation");
    install_tui_png(&session_id, tui_png.clone());
    set_session_screen_viewport(&session_id, viewport);
    assert_eq!(session_png_encode_count(&session_id), 0);

    let (path_a, first) = request_png(&xdg, &session_id);
    let count_after_first = session_png_encode_count(&session_id);
    let (path_b, second) = request_png(&xdg, &session_id);
    let count_after_second = session_png_encode_count(&session_id);
    let _ = std::fs::remove_file(&path_a);
    let _ = std::fs::remove_file(&path_b);

    assert_eq!(first, tui_png);
    assert_eq!(second, first);
    assert_eq!(
        count_after_first, 1,
        "first screenshot request encodes once, got {count_after_first}"
    );
    assert_eq!(
        count_after_second, 1,
        "repeated screenshot of the same buffer generation must reuse the cached PNG, encode_count={count_after_second}"
    );
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_png_recodes_when_buffer_generation_changes() {
    let session_id = unique_session("recode");
    let (xdg, _listener) = bind_l1(&session_id);
    let first_tui = png_of("FIRST_TUI_BUFFER");
    let second_tui = png_of("SECOND_TUI_BUFFER");
    let first_grid = grid("generation-one");
    let second_grid = grid("generation-two");
    assert_ne!(
        viewport_buffer_generation(&first_grid),
        viewport_buffer_generation(&second_grid)
    );

    install_tui_png(&session_id, first_tui.clone());
    set_session_screen_viewport(&session_id, first_grid);
    let (path_a, first) = request_png(&xdg, &session_id);
    let count_after_first = session_png_encode_count(&session_id);

    install_tui_png(&session_id, second_tui.clone());
    set_session_screen_viewport(&session_id, second_grid);
    let (path_b, second) = request_png(&xdg, &session_id);
    let count_after_second = session_png_encode_count(&session_id);
    let _ = std::fs::remove_file(&path_a);
    let _ = std::fs::remove_file(&path_b);

    assert_eq!(first, first_tui);
    assert_eq!(second, second_tui);
    assert_ne!(second, first);
    assert_eq!(count_after_first, 1);
    assert_eq!(
        count_after_second, 2,
        "a new buffer generation must encode again, encode_count={count_after_second}"
    );
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_text_and_ocr_do_not_encode_png() {
    let session_id = unique_session("ocr");
    let (xdg, _listener) = bind_l1(&session_id);
    let mut viewport = grid("ocr-rows");
    viewport.ocr = Some("HELLO".into());
    install_tui_png(&session_id, png_of("SHOULD_NOT_ENCODE"));
    set_session_screen_viewport(&session_id, viewport);

    let text = send_screen(&xdg, &session_id).expect("text rows without --png");
    assert!(
        text.rows.iter().any(|row| row.contains("ocr-rows")),
        "text-only bus screen must keep presented rows, got {:?}",
        text.rows
    );
    assert_eq!(
        session_png_encode_count(&session_id),
        0,
        "bus screen without --png must not encode PNG"
    );

    let ocr_reply = send_screen_request(
        &xdg,
        &session_id,
        &ScreenRequest {
            ansi: false,
            png: None,
            subagent: None,
            ocr: true,
        },
    )
    .expect("bus screen --ocr");
    assert_eq!(
        ocr_reply.ocr.as_deref(),
        Some("HELLO"),
        "bus screen --ocr must still return stored OCR without a PNG request"
    );
    assert_eq!(
        session_png_encode_count(&session_id),
        0,
        "bus screen --ocr must not eagerly encode PNG"
    );
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_png_no_presented_without_viewport() {
    let session_id = unique_session("none");
    let (xdg, _listener) = bind_l1(&session_id);
    let err = send_screen(&xdg, &session_id).expect_err("no published grid");
    assert_eq!(err.to_string(), "no_presented");
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_png_no_stale_from_set_session_screen_viewport() {
    let session_id = unique_session("stale");
    let (xdg, _listener) = bind_l1(&session_id);
    let stale_png = png_of("PREVIOUS_VIEWPORT_PNG");
    let latest_tui_png = png_of("CURRENT_VIEWPORT_PNG");
    let mut previous = grid("previous-viewport");
    previous.png_bytes = Some(stale_png.clone());
    let current = grid("current-viewport");
    install_tui_png(&session_id, latest_tui_png.clone());
    set_session_screen_viewport(&session_id, previous);
    set_session_screen_viewport(&session_id, current);

    let (path, written) = request_png(&xdg, &session_id);
    let _ = std::fs::remove_file(&path);
    assert_ne!(
        written, stale_png,
        "set_session_screen_viewport must not carry a stale PNG onto a newer grid"
    );
    assert_eq!(
        written, latest_tui_png,
        "bus screen --png after a newer viewport must encode the latest presented frame"
    );
}

#[cfg(unix)]
#[serial_test::serial(bus_screen_png_lazy)]
#[test]
fn bus_screen_png_stored_tui_uses_encode_ratatui_buffer_as_png() {
    let session_id = unique_session("tui-enc");
    let (xdg, _listener) = bind_l1(&session_id);
    let latest = grid("presented-tui-buffer");
    let latest_tui_png = png_of("ENCODE_RATATUI_BUFFER");
    let rows_fallback = encode_viewport_as_png(&latest).expect("rows fallback");
    assert_ne!(
        latest_tui_png, rows_fallback,
        "stored TUI buffer PNG must not equal encode_viewport_rows_as_png"
    );
    install_tui_png(&session_id, latest_tui_png.clone());
    set_session_screen_viewport(&session_id, latest);

    let (path, written) = request_png(&xdg, &session_id);
    let _ = std::fs::remove_file(&path);
    assert_eq!(
        written, latest_tui_png,
        "stored TUI buffer must use encode_ratatui_buffer_as_png, not encode_viewport_rows_as_png"
    );
    assert_ne!(
        written, rows_fallback,
        "stored TUI buffer must use encode_ratatui_buffer_as_png, not encode_viewport_rows_as_png"
    );
}
