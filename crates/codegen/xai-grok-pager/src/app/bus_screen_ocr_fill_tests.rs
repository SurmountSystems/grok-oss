//! Ordinary `kind: screen` fills `viewport.ocr` from the ratatui Buffer.
//!
//! Not the stuffed-HELLO shell tests. Zero PNG. Zero system tesseract.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use std::path::{Path, PathBuf};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, bind_session_socket, send_screen_request,
    set_session_screen_viewport,
};
use xai_grok_shell::session_bus::screen::{ScreenRequest, screen_snapshot};

use super::{viewport_from_buffer, viewport_from_buffer_inner, viewport_from_buffer_with_png};
#[cfg(unix)]
use crate::app::bus_listen::publish_last_presented_buffer;
use crate::test_util::EnvVarGuard;

fn compact_letters(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Dark-themed 8x16-class TUI cells (same class as HB-13 / grok-oss 1.0.45 chrome).
fn dark_themed_hello_buffer() -> Buffer {
    let area = Rect::new(0, 0, 16, 3);
    let mut buf = Buffer::empty(area);
    buf.set_style(
        area,
        Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10)),
    );
    buf.set_string(
        1,
        1,
        "HELLO",
        Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10)),
    );
    buf
}

fn with_blocked_system_tesseract<T>(f: impl FnOnce(&Path, &Path) -> T) -> T {
    let tmp = tempfile::tempdir().expect("tempdir");
    let tmp_path = tmp.path().to_path_buf();
    let marker = tmp_path.join("tesseract-shelled-out");
    let fake_bin = tmp_path.join("bin");
    std::fs::create_dir_all(&fake_bin).expect("fake bin dir");
    let fake_tesseract = fake_bin.join("tesseract");
    let script = format!(
        "#!/bin/sh\nprintf shelled > '{}'\nexit 1\n",
        marker.display()
    );
    std::fs::write(&fake_tesseract, script).expect("write fake tesseract");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&fake_tesseract)
            .expect("fake tesseract metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_tesseract, perms).expect("chmod fake tesseract");
    }
    let old_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{old_path}", fake_bin.display());
    let tmp_str = tmp_path.to_string_lossy().into_owned();
    let _tmpdir = EnvVarGuard::set("TMPDIR", tmp_str.as_str());
    let _tmp = EnvVarGuard::set("TMP", tmp_str.as_str());
    let _temp = EnvVarGuard::set("TEMP", tmp_str.as_str());
    let _path = EnvVarGuard::set("PATH", new_path.as_str());
    f(&tmp_path, &marker)
}

fn unique_session_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!(
        "eocr-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(unix)]
fn short_temp() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700))
        .expect("chmod runtime dir");
    let path = tmp.path().to_path_buf();
    (tmp, path)
}

/// Ordinary `kind: screen` / `viewport_from_buffer` fills OCR from the Buffer.
/// Zero PNG. Zero system tesseract. Does not stuff HELLO.
#[cfg(unix)]
#[test]
#[serial_test::serial]
fn ordinary_kind_screen_viewport_from_buffer_fills_ocr_from_ratatui_buffer_without_png_or_system_tesseract()
 {
    with_blocked_system_tesseract(|tmp, marker| {
        let buffer = dark_themed_hello_buffer();
        let ordinary = viewport_from_buffer(&buffer);
        assert!(
            ordinary.png_bytes.is_none(),
            "ordinary viewport_from_buffer must not encode PNG; got png_bytes={:?}",
            ordinary.png_bytes.as_ref().map(Vec::len)
        );
        let ordinary_ocr = ordinary.ocr.as_deref().unwrap_or("");
        assert!(
            compact_letters(ordinary_ocr).contains("HELLO"),
            "ordinary viewport_from_buffer must OCR the Buffer via ocr_ratatui_buffer_in_memory; got {ordinary_ocr:?}"
        );

        let viewport = viewport_from_buffer_inner(&buffer, false, true);
        assert!(
            viewport.png_bytes.is_none(),
            "ordinary-screen OCR fill must not encode PNG; got png_bytes={:?}",
            viewport.png_bytes.as_ref().map(Vec::len)
        );
        let ocr = viewport.ocr.as_deref().unwrap_or("");
        assert!(
            compact_letters(ocr).contains("HELLO"),
            "viewport_from_buffer_inner must OCR the Buffer via ocr_ratatui_buffer_in_memory when ocr is true; got {ocr:?}"
        );

        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        let request = ScreenRequest {
            ansi: false,
            png: None,
            subagent: None,
            ocr: true,
        };
        let reply = screen_snapshot(&repo, &request, &viewport).expect("ordinary screen snapshot");
        assert!(
            reply.png.is_none(),
            "ordinary kind: screen --ocr must not write a PNG file"
        );
        let reply_ocr = reply.ocr.as_deref().unwrap_or("");
        assert!(
            compact_letters(reply_ocr).contains("HELLO"),
            "ordinary kind: screen must copy Buffer OCR into the reply; got {reply_ocr:?}"
        );

        let (_keep, xdg) = short_temp();
        let session_id = unique_session_id();
        let _listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id: &session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        publish_last_presented_buffer(&session_id, &buffer);
        let live_request = ScreenRequest {
            ansi: false,
            png: None,
            subagent: None,
            ocr: true,
        };
        let live = send_screen_request(&xdg, &session_id, &live_request)
            .expect("ordinary kind: screen --ocr");
        let live_ocr = live.ocr.as_deref().unwrap_or("");
        assert!(
            compact_letters(live_ocr).contains("HELLO"),
            "published ordinary kind: screen must fill OCR from the Buffer (write_screen_ok copies stored viewport.ocr); got {live_ocr:?}"
        );

        let session_rows = unique_session_id();
        let _listener_rows = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id: &session_rows,
            layer: SessionLayer::L1,
        })
        .expect("bind rows-first");
        set_session_screen_viewport(&session_rows, viewport_from_buffer(&buffer));
        set_session_screen_viewport(&session_rows, viewport_from_buffer_with_png(&buffer));
        let rows_first = send_screen_request(&xdg, &session_rows, &live_request)
            .expect("ordinary kind: screen --ocr after rows-first then PNG");
        let rows_first_ocr = rows_first.ocr.as_deref().unwrap_or("");
        assert!(
            compact_letters(rows_first_ocr).contains("HELLO"),
            "rows-first encode then PNG must keep Buffer OCR for write_screen_ok; got {rows_first_ocr:?}"
        );
        assert!(!marker.exists(), "must not shell out to system tesseract");
        let pngs: Vec<_> = std::fs::read_dir(tmp)
            .expect("read tmp")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
            .collect();
        assert!(
            pngs.is_empty(),
            "ordinary-screen OCR fill must not write PNG files, got {pngs:?}"
        );
    });
}
