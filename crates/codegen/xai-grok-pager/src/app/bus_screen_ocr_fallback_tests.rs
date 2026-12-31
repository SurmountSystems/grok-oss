//! CLI `--ocr` fallback when an older live L1 returns PNG and omits `ocr`.

use super::{ocr_from_screen_reply, viewport_from_buffer_inner};
use crate::test_util::EnvVarGuard;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing_subscriber::fmt::MakeWriter;
use xai_grok_pager_render::tui_screenshot::{
    encode_ratatui_buffer_as_png, ocr_ratatui_buffer_in_memory,
};
use xai_grok_shell::session_bus::screen::{ScreenReply, ScreenRequest, screen_snapshot};

#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for CapturedLogs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogs;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn capture_logs(f: impl FnOnce()) -> String {
    let logs = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::ERROR)
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, f);
    logs.text()
}

fn ocr_from_screen_reply_source() -> &'static str {
    const SRC: &str = include_str!("bus_screen.rs");
    let start = SRC
        .find("pub(crate) fn ocr_from_screen_reply")
        .expect("ocr_from_screen_reply must exist");
    let rest = &SRC[start..];
    let end = rest
        .find("\nfn print_screen_reply")
        .expect("print_screen_reply must follow ocr_from_screen_reply");
    &rest[..end]
}

fn compact_letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase()
}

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

/// Older L1: PNG succeeds, `ocr` omitted. CLI `--ocr` must fill via embedded Tesseract.
#[test]
#[serial_test::serial]
fn bus_screen_ocr_falls_back_to_embedded_tesseract_when_server_omits_ocr() {
    with_blocked_system_tesseract(|tmp, marker| {
        let buffer = dark_themed_hello_buffer();
        let fixture = ocr_ratatui_buffer_in_memory(&buffer).expect("fixture Buffer OCR");
        assert!(
            compact_letters(&fixture).contains("HELLO"),
            "fixture Buffer must OCR HELLO via ocr_ratatui_buffer_in_memory; got {fixture:?}"
        );

        let viewport = viewport_from_buffer_inner(&buffer, true, false);
        assert!(viewport.png_bytes.is_some(), "old L1 still encodes PNG");
        assert!(
            viewport.ocr.is_none(),
            "old L1 omits ocr even when PNG succeeded; got {:?}",
            viewport.ocr
        );

        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        let png = tmp.join("old-l1.png");
        let request = ScreenRequest {
            ansi: false,
            png: Some(png.clone()),
            subagent: None,
            ocr: true,
        };
        let reply = screen_snapshot(&repo, &request, &viewport).expect("old L1 screen.ok");
        assert!(
            reply.png.as_ref().is_some_and(|p| p == &png),
            "server reply must include the captured PNG; got {:?}",
            reply.png
        );
        assert!(
            reply.ocr.is_none(),
            "server reply must omit ocr; got {:?}",
            reply.ocr
        );
        let png_bytes = std::fs::read(&png).expect("read captured PNG");
        assert!(
            png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "captured PNG must keep PNG magic"
        );

        let filled = ocr_from_screen_reply(true, &reply);
        let filled_text = filled.as_deref().unwrap_or("");
        assert!(
            compact_letters(filled_text).contains("HELLO"),
            "CLI --ocr must fill OCR from the captured PNG via embedded in-memory Tesseract when the server omitted ocr; got {filled_text:?}"
        );
        assert!(!marker.exists(), "must not shell out to system tesseract");
    });
}

/// After `just install`, live `--ocr` must re-OCR the PNG. Stale L1 `ocr` is not enough.
#[test]
#[serial_test::serial]
fn bus_screen_ocr_reocrs_png_when_l1_already_filled_stale_ocr() {
    with_blocked_system_tesseract(|tmp, marker| {
        let buffer = dark_themed_hello_buffer();
        let png = tmp.join("stale-l1.png");
        let png_bytes = encode_ratatui_buffer_as_png(&buffer).expect("encode HELLO PNG");
        std::fs::write(&png, png_bytes).expect("write HELLO PNG");
        let reply = ScreenReply {
            png: Some(png),
            ocr: Some("STALE-L1-OCR GROK 055 HE-13".into()),
            ..ScreenReply::default()
        };
        let filled = ocr_from_screen_reply(true, &reply);
        let filled_text = filled.as_deref().unwrap_or("");
        assert!(
            compact_letters(filled_text).contains("HELLO"),
            "CLI --ocr must re-OCR the captured PNG instead of printing stale L1 ocr; got {filled_text:?}"
        );
        assert!(
            !filled_text.contains("STALE-L1-OCR"),
            "stale L1 ocr must not win over PNG OCR; got {filled_text:?}"
        );
        assert!(!marker.exists(), "must not shell out to system tesseract");
    });
}

/// Accuracy path: PNG read and embedded OCR errors must not be dropped via `.ok()`.
#[test]
fn ocr_from_screen_reply_does_not_drop_read_or_ocr_errors_via_ok() {
    let fn_src = ocr_from_screen_reply_source();
    assert!(
        !fn_src.contains(".ok()"),
        "ocr_from_screen_reply must not swallow PNG read or OCR errors via .ok(); got:\n{fn_src}"
    );
    assert!(
        !fn_src.contains("std::fs::read(png).ok()"),
        "PNG read errors must not be omitted via .ok(); got:\n{fn_src}"
    );
    assert!(
        !fn_src.contains("ocr_png_bytes_in_memory(&bytes).ok()"),
        "embedded OCR errors must not be omitted via .ok(); got:\n{fn_src}"
    );
}

/// Missing captured PNG: CLI fallback stays None and logs at error (unified.jsonl / tracing).
#[test]
fn bus_screen_ocr_logs_png_read_failure_instead_of_swallowing() {
    let missing = PathBuf::from("/tmp/grok-oss-ocr-fallback-missing-does-not-exist.png");
    let reply = ScreenReply {
        png: Some(missing.clone()),
        ocr: None,
        ..ScreenReply::default()
    };
    let mut filled = Some(String::from("unset"));
    let logs = capture_logs(|| {
        filled = ocr_from_screen_reply(true, &reply);
    });
    assert!(
        filled.is_none(),
        "CLI fallback cannot invent OCR when the captured PNG cannot be read; got {filled:?}"
    );
    assert!(
        logs.contains("ERROR"),
        "PNG read failure must be logged at error so unified.jsonl can show it; got {logs:?}"
    );
    assert!(
        logs.contains("CLI --ocr failed to read captured PNG for client OCR fallback"),
        "error log must name the client OCR PNG read failure; got {logs:?}"
    );
    let path = missing.display().to_string();
    assert!(
        logs.contains(&path),
        "error log must include the missing PNG path {path}; got {logs:?}"
    );
}

/// Unreadable captured PNG bytes: CLI fallback stays None and logs the OCR error.
#[test]
fn bus_screen_ocr_logs_embedded_tesseract_failure_instead_of_swallowing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let png = tmp.path().join("not-a-png.png");
    std::fs::write(&png, b"not a png").expect("write garbage PNG");
    let reply = ScreenReply {
        png: Some(png.clone()),
        ocr: None,
        ..ScreenReply::default()
    };
    let mut filled = Some(String::from("unset"));
    let logs = capture_logs(|| {
        filled = ocr_from_screen_reply(true, &reply);
    });
    assert!(
        filled.is_none(),
        "CLI fallback cannot invent OCR when embedded Tesseract fails; got {filled:?}"
    );
    assert!(
        logs.contains("ERROR"),
        "OCR failure must be logged at error so unified.jsonl can show it; got {logs:?}"
    );
    assert!(
        logs.contains("CLI --ocr failed to OCR captured PNG via embedded Tesseract"),
        "error log must name the embedded Tesseract failure; got {logs:?}"
    );
    let path = png.display().to_string();
    assert!(
        logs.contains(&path),
        "error log must include the captured PNG path {path}; got {logs:?}"
    );
}
