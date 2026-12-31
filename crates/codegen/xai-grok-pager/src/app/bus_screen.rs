//! `grok-oss bus screen` / `grok-oss eyes screen` — last presented TUI grid.
//!
//! Read-only. Does not drain acts. Capture is the stored last presented
//! ratatui buffer (live painted frame), not a Wayland/X11 grab and not
//! `pending_tui_screenshot`. PNG path must be absolute and outside the git
//! working tree.

use anyhow::{Context, Result, bail};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use serde_json::json;
use std::path::{Path, PathBuf};
use unicode_width::UnicodeWidthStr;
use xai_grok_pager_render::tui_screenshot::{
    capture_buffer_to_png_file, encode_ratatui_buffer_as_png, ocr_png_bytes_in_memory,
    ocr_ratatui_buffer_in_memory,
};
use xai_grok_shell::session_bus::listen::{send_screen_request, send_screen_subagent_request};
use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};
use xai_grok_shell::session_bus::screen::{
    ScreenError, ScreenReply, ScreenRequest, ScreenViewport, git_working_tree_root,
    refuse_repo_png_path as refuse_png_under_repo_root,
};

/// Jail PNG paths against the git working tree root of `start`, not cwd.
/// When `start` is not inside a git repo, a Nix/rsync snapshot still jails
/// against `start` if it has `flake.nix` or `Cargo.toml`. Otherwise absolute
/// paths are allowed (`bus screen --png /tmp/foo/bar.png` from cwd `/tmp/foo`).
fn png_jail_root(start: &Path) -> Option<PathBuf> {
    let git_root = git_working_tree_root(start);
    if git_root.join(".git").exists() {
        return Some(git_root);
    }
    if start.join("Cargo.toml").exists() || start.join("flake.nix").exists() {
        return Some(start.to_path_buf());
    }
    None
}

fn refuse_repo_png_path(png: &Path, start: &Path) -> Result<PathBuf, ScreenError> {
    match png_jail_root(start) {
        Some(root) => refuse_png_under_repo_root(png, &root),
        None if png.is_absolute() => Ok(png.to_path_buf()),
        None => refuse_png_under_repo_root(png, start),
    }
}

/// Run `bus screen` against the session bus. Does not start a PTY.
pub fn run_screen(
    session: Option<&str>,
    ansi: bool,
    png: Option<&Path>,
    subagent: Option<&str>,
    ocr: bool,
) -> Result<()> {
    let (xdg, grok_home) = super::bus_cmd::runtime_paths()?;
    let session_id = match session {
        Some(name) => super::bus_cmd::resolve_unique_session(&xdg, &grok_home, name)?,
        None => {
            let rows = bus_sessions(&BusListContext {
                xdg_runtime_dir: &xdg,
                grok_home: &grok_home,
            })
            .context("bus sessions")?;
            match rows.as_slice() {
                [only] => only.id.clone(),
                [] => return super::bus_cmd::print_err("no_session"),
                _ => bail!("pass a session id: grok-oss bus screen <session>"),
            }
        }
    };
    if let Some(png) = png {
        let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        if refuse_repo_png_path(png, &start).is_err() {
            return super::bus_cmd::print_err("png_path");
        }
    }
    if let Some(subagent_id) = subagent {
        if !super::agent_view::subagent_screen::is_valid_subagent_id(subagent_id) {
            return super::bus_cmd::print_err("invalid_subagent");
        }
        let (png_path, temp_ocr_png) = match screen_png_request(png, ocr) {
            Some(pair) => pair,
            None => return super::bus_cmd::print_err("png_path"),
        };
        let request = ScreenRequest {
            ansi,
            png: png_path,
            subagent: Some(subagent_id.to_owned()),
            ocr,
        };
        return match send_screen_subagent_request(&xdg, &session_id, &request) {
            Ok(reply) => {
                let hide_png = temp_ocr_png.is_some();
                let printed = print_bus_screen_reply(&reply, ansi, ocr, hide_png);
                drop(temp_ocr_png);
                printed
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::InvalidInput
                        | std::io::ErrorKind::InvalidData
                ) =>
            {
                super::bus_cmd::print_err(&err.to_string())
            }
            Err(_) => super::bus_cmd::print_err("no_session"),
        };
    }
    #[cfg(unix)]
    if let Some(buffer) = super::bus_listen::last_presented_buffer_for(&session_id) {
        return print_screen_from_buffer(&buffer, ansi, png, ocr);
    }
    let (png_path, temp_ocr_png) = match screen_png_request(png, ocr) {
        Some(pair) => pair,
        None => return super::bus_cmd::print_err("png_path"),
    };
    let request = ScreenRequest {
        ansi,
        png: png_path,
        subagent: None,
        ocr,
    };
    match send_screen_request(&xdg, &session_id, &request) {
        Ok(reply) => {
            let hide_png = temp_ocr_png.is_some();
            let printed = print_bus_screen_reply(&reply, ansi, ocr, hide_png);
            drop(temp_ocr_png);
            printed
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            super::bus_cmd::print_err(&err.to_string())
        }
        Err(_) => super::bus_cmd::print_err("no_session"),
    }
}

fn print_screen_from_buffer(
    buffer: &Buffer,
    ansi: bool,
    png: Option<&Path>,
    ocr: bool,
) -> Result<()> {
    let viewport = viewport_from_buffer_inner(buffer, false, ocr);
    let png_written = if let Some(png) = png {
        let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let path = match refuse_repo_png_path(png, &start) {
            Ok(path) => path,
            Err(_) => return super::bus_cmd::print_err("png_path"),
        };
        if capture_buffer_to_png_file(buffer, &path).is_err() {
            return super::bus_cmd::print_err("png_write");
        }
        Some(path)
    } else {
        None
    };
    print_screen_reply(
        viewport.width,
        viewport.height,
        &viewport.rows,
        viewport.ansi.as_deref(),
        ansi,
        png_written.as_deref(),
        None,
        viewport.ocr.as_deref(),
    )
}

/// Temp PNG for `--ocr` without `--png`. Deleted after the CLI OCRs it.
struct TempOcrPng(PathBuf);

impl Drop for TempOcrPng {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// PNG path on the screen request. `--ocr` without `--png` asks for a temp file
/// under `std::env::temp_dir()` so an older L1 that omits `ocr` still leaves
/// bytes the CLI can OCR. The temp path is jailed outside the git working tree.
fn screen_png_request(
    png: Option<&Path>,
    ocr: bool,
) -> Option<(Option<PathBuf>, Option<TempOcrPng>)> {
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    if let Some(png) = png {
        return refuse_repo_png_path(png, &start)
            .ok()
            .map(|path| (Some(path), None));
    }
    if !ocr {
        return Some((None, None));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = std::env::temp_dir().join(format!(
        "grok-oss-bus-screen-ocr-{}-{nanos}.png",
        std::process::id()
    ));
    refuse_repo_png_path(&temp, &start)
        .ok()
        .map(|path| (Some(path.clone()), Some(TempOcrPng(path))))
}

fn print_bus_screen_reply(
    reply: &ScreenReply,
    want_ansi: bool,
    ocr: bool,
    hide_png: bool,
) -> Result<()> {
    let ocr_text = ocr_from_screen_reply(ocr, reply);
    print_screen_reply(
        reply.width,
        reply.height,
        &reply.rows,
        reply.ansi.as_deref(),
        want_ansi,
        if hide_png { None } else { reply.png.as_deref() },
        reply.subagent.as_deref(),
        ocr_text.as_deref(),
    )
}

fn row_cell_width(row: &str) -> u16 {
    let chars = u16::try_from(row.chars().count()).unwrap_or(u16::MAX);
    let cells = u16::try_from(UnicodeWidthStr::width(row)).unwrap_or(u16::MAX);
    chars.max(cells)
}

/// Rebuild a dark-themed ratatui Buffer from session-bus reply rows.
/// Mixed case lives in the rows; L1 5×7 PNG bytes do not.
fn buffer_from_reply_rows(reply: &ScreenReply) -> Option<Buffer> {
    if reply.rows.is_empty() {
        return None;
    }
    let mut width = reply.width;
    for row in &reply.rows {
        width = width.max(row_cell_width(row));
    }
    if width == 0 {
        return None;
    }
    let mut height = reply.height;
    if let Ok(row_count) = u16::try_from(reply.rows.len()) {
        height = height.max(row_count);
    }
    if height == 0 {
        return None;
    }
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    let style = Style::default()
        .fg(Color::Rgb(220, 220, 220))
        .bg(Color::Rgb(10, 10, 10));
    buffer.set_style(area, style);
    for (index, row) in reply.rows.iter().enumerate() {
        let Ok(y) = u16::try_from(index) else {
            break;
        };
        if y >= height {
            break;
        }
        if row.is_empty() {
            continue;
        }
        buffer.set_string(0, y, row, style);
    }
    Some(buffer)
}

/// CLI `--ocr` after a `kind: screen.ok` reply.
///
/// Rebuild a ratatui Buffer from reply rows and OCR 8×16
/// (`encode_ratatui_buffer_as_png` then `ocr_png_bytes_in_memory`).
/// Do not OCR L1 5×7 captured PNG bytes when rows are present.
/// Overwrite `--png` with that 8×16 encoding. When rows are empty,
/// OCR the captured PNG. If that fails, use stored `ocr` when present.
#[must_use]
pub(crate) fn ocr_from_screen_reply(want_ocr: bool, reply: &ScreenReply) -> Option<String> {
    if !want_ocr {
        return None;
    }
    if let Some(buffer) = buffer_from_reply_rows(reply) {
        match encode_ratatui_buffer_as_png(&buffer) {
            Ok(bytes) => {
                if let Some(png) = reply.png.as_ref() {
                    if let Err(err) = std::fs::write(png, &bytes) {
                        tracing::error!(
                            error = %err,
                            path = %png.display(),
                            "CLI --ocr failed to overwrite captured PNG with 8x16 encode of reply rows"
                        );
                    }
                }
                match ocr_png_bytes_in_memory(&bytes) {
                    Ok(text) => return Some(text),
                    Err(err) => {
                        tracing::error!(
                            error = %err,
                            "CLI --ocr failed to OCR 8x16 PNG rebuilt from reply rows"
                        );
                    }
                }
            }
            Err(err) => {
                tracing::error!(
                    error = %err,
                    "CLI --ocr failed to encode 8x16 PNG from reply rows"
                );
            }
        }
        return reply.ocr.clone();
    }
    if let Some(png) = reply.png.as_ref() {
        match std::fs::read(png) {
            Ok(bytes) => match ocr_png_bytes_in_memory(&bytes) {
                Ok(text) => return Some(text),
                Err(err) => {
                    tracing::error!(
                        error = %err,
                        path = %png.display(),
                        "CLI --ocr failed to OCR captured PNG via embedded Tesseract"
                    );
                }
            },
            Err(err) => {
                tracing::error!(
                    error = %err,
                    path = %png.display(),
                    "CLI --ocr failed to read captured PNG for client OCR fallback"
                );
            }
        }
    }
    reply.ocr.clone()
}

fn print_screen_reply(
    width: u16,
    height: u16,
    rows: &[String],
    stored_ansi: Option<&str>,
    want_ansi: bool,
    png: Option<&Path>,
    subagent: Option<&str>,
    ocr: Option<&str>,
) -> Result<()> {
    let mut extra = json!({
        "width": width,
        "height": height,
        "rows": rows.join("\n"),
    });
    if want_ansi {
        if let Some(object) = extra.as_object_mut() {
            object.insert(
                "ansi".to_owned(),
                json!(
                    stored_ansi
                        .map(str::to_owned)
                        .unwrap_or_else(|| rows.join("\n"))
                ),
            );
        }
    }
    if let Some(png) = png {
        if let Some(object) = extra.as_object_mut() {
            object.insert("png".to_owned(), json!(png.display().to_string()));
        }
    }
    if let Some(ocr) = ocr {
        if let Some(object) = extra.as_object_mut() {
            object.insert("ocr".to_owned(), json!(ocr));
        }
    }
    let kind = if let Some(subagent) = subagent {
        if let Some(object) = extra.as_object_mut() {
            object.insert("subagent".to_owned(), json!(subagent));
        }
        "screen.subagent"
    } else {
        "screen"
    };
    super::bus_cmd::print_ok_fields(kind, extra, 0)
}

/// Convert a stored last-presented buffer into a session-bus viewport.
/// Empty `symbol()` is a wide-char spacer (same skip as pager-render `buffer_text`).
/// Rows, ANSI, and in-memory OCR. PNG encode is not on this path (G8 midstream).
pub(crate) fn viewport_from_buffer(buffer: &Buffer) -> ScreenViewport {
    viewport_from_buffer_inner(buffer, false, true)
}

/// Same grid as [`viewport_from_buffer`], plus `encode_ratatui_buffer_as_png` of `buffer`.
/// PNG only: OCR is filled by [`viewport_from_buffer`]. `set_session_screen_viewport`
/// keeps a prior `ocr` when this path leaves it `None`.
pub(crate) fn viewport_from_buffer_with_png(buffer: &Buffer) -> ScreenViewport {
    viewport_from_buffer_inner(buffer, true, false)
}

/// Same grid as [`viewport_from_buffer`], plus in-memory OCR when `ocr` is true.
/// Ordinary `kind: screen` `--ocr` stores that text on the published viewport.
pub(crate) fn viewport_from_buffer_inner(
    buffer: &Buffer,
    encode_png: bool,
    ocr: bool,
) -> ScreenViewport {
    let area = buffer.area;
    let mut rows = Vec::with_capacity(usize::from(area.height));
    let mut ansi_rows = Vec::with_capacity(usize::from(area.height));
    for row in 0..area.height {
        let mut line = String::new();
        let mut ansi_line = String::new();
        let mut active_sgr = String::new();
        for col in 0..area.width {
            let Some(cell) = cell_at(
                buffer,
                area.x.saturating_add(col),
                area.y.saturating_add(row),
            ) else {
                continue;
            };
            let symbol = cell.symbol();
            if symbol.is_empty() {
                continue;
            }
            line.push_str(symbol);
            let sgr = cell_sgr(cell);
            if sgr != active_sgr {
                if !active_sgr.is_empty() {
                    ansi_line.push_str("\x1b[0m");
                }
                ansi_line.push_str(&sgr);
                active_sgr = sgr;
            }
            ansi_line.push_str(symbol);
        }
        if !active_sgr.is_empty() {
            ansi_line.push_str("\x1b[0m");
        }
        rows.push(line);
        ansi_rows.push(ansi_line);
    }
    ScreenViewport {
        width: area.width,
        height: area.height,
        rows,
        ansi: Some(ansi_rows.join("\r\n")),
        png_bytes: if encode_png {
            encode_ratatui_buffer_as_png(buffer).ok()
        } else {
            None
        },
        ocr: if ocr {
            ocr_ratatui_buffer_in_memory(buffer).ok()
        } else {
            None
        },
    }
}

fn cell_at(buffer: &Buffer, x: u16, y: u16) -> Option<&Cell> {
    buffer.cell((x, y))
}

fn cell_sgr(cell: &Cell) -> String {
    let mut codes: Vec<u8> = Vec::new();
    if cell.modifier.contains(Modifier::BOLD) {
        codes.push(1);
    }
    if cell.modifier.contains(Modifier::DIM) {
        codes.push(2);
    }
    if cell.modifier.contains(Modifier::ITALIC) {
        codes.push(3);
    }
    if cell.modifier.contains(Modifier::UNDERLINED) {
        codes.push(4);
    }
    if cell.modifier.contains(Modifier::SLOW_BLINK) {
        codes.push(5);
    }
    if cell.modifier.contains(Modifier::RAPID_BLINK) {
        codes.push(6);
    }
    if cell.modifier.contains(Modifier::REVERSED) {
        codes.push(7);
    }
    if cell.modifier.contains(Modifier::HIDDEN) {
        codes.push(8);
    }
    if cell.modifier.contains(Modifier::CROSSED_OUT) {
        codes.push(9);
    }
    push_color_sgr(&mut codes, cell.fg, true);
    push_color_sgr(&mut codes, cell.bg, false);
    if codes.is_empty() {
        return String::new();
    }
    let mut out = String::from("\x1b[");
    for (i, code) in codes.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        out.push_str(&code.to_string());
    }
    out.push('m');
    out
}

fn push_color_sgr(codes: &mut Vec<u8>, color: Color, foreground: bool) {
    match color {
        Color::Reset => {}
        Color::Black => codes.push(if foreground { 30 } else { 40 }),
        Color::Red => codes.push(if foreground { 31 } else { 41 }),
        Color::Green => codes.push(if foreground { 32 } else { 42 }),
        Color::Yellow => codes.push(if foreground { 33 } else { 43 }),
        Color::Blue => codes.push(if foreground { 34 } else { 44 }),
        Color::Magenta => codes.push(if foreground { 35 } else { 45 }),
        Color::Cyan => codes.push(if foreground { 36 } else { 46 }),
        Color::Gray => codes.push(if foreground { 37 } else { 47 }),
        Color::DarkGray => codes.push(if foreground { 90 } else { 100 }),
        Color::LightRed => codes.push(if foreground { 91 } else { 101 }),
        Color::LightGreen => codes.push(if foreground { 92 } else { 102 }),
        Color::LightYellow => codes.push(if foreground { 93 } else { 103 }),
        Color::LightBlue => codes.push(if foreground { 94 } else { 104 }),
        Color::LightMagenta => codes.push(if foreground { 95 } else { 105 }),
        Color::LightCyan => codes.push(if foreground { 96 } else { 106 }),
        Color::White => codes.push(if foreground { 97 } else { 107 }),
        Color::Indexed(n) => {
            codes.push(if foreground { 38 } else { 48 });
            codes.push(5);
            codes.push(n);
        }
        Color::Rgb(r, g, b) => {
            codes.push(if foreground { 38 } else { 48 });
            codes.push(2);
            codes.push(r);
            codes.push(g);
            codes.push(b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ocr_from_screen_reply, refuse_repo_png_path};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};
    use std::path::Path;
    use xai_grok_pager_render::tui_screenshot::encode_ratatui_buffer_as_png;
    use xai_grok_shell::session_bus::screen::{ScreenReply, git_working_tree_root};

    fn compact_letters(text: &str) -> String {
        text.chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_uppercase()
    }

    fn dark_themed_hello_buffer() -> Buffer {
        let area = Rect::new(0, 0, 16, 3);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(1, 1, "HELLO", style);
        buf
    }

    fn dark_themed_mixed_case_rows() -> (Buffer, ScreenReply) {
        let line = "HB-13 tasks 0/5 Surmount";
        let width =
            u16::try_from(line.chars().count().saturating_add(2)).expect("line width fits u16");
        let height = 3u16;
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(1, 1, line, style);
        let pad = " ".repeat(usize::from(width));
        let mut middle = String::from(" ");
        middle.push_str(line);
        middle.push(' ');
        let rows = vec![pad.clone(), middle, pad];
        let reply = ScreenReply {
            width,
            height,
            rows,
            ..ScreenReply::default()
        };
        (buf, reply)
    }

    #[test]
    fn refuse_repo_png_path_uses_git_working_tree_root_not_cwd_so_tmp_png_from_tmp_foo_is_allowed()
    {
        let src = include_str!("bus_screen.rs");
        assert!(
            src.contains("git_working_tree_root"),
            "bus_screen --png must jail against git_working_tree_root, not cwd (see run_screen png check)"
        );

        let tmp_foo = tempfile::tempdir().expect("tmp foo");
        let png = tmp_foo.path().join("bar.png");
        let git_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert!(
            git_root.join(".git").exists() || git_root.parent().is_some(),
            "test fixture: CARGO_MANIFEST_DIR must sit in a git working tree, got {}",
            git_root.display()
        );
        assert!(
            !png.starts_with(&git_root),
            "fixture: {} must sit outside the git working tree {}",
            png.display(),
            git_root.display()
        );

        let git_compare = refuse_repo_png_path(&png, &git_root);
        assert!(
            git_compare.is_ok(),
            "git-root compare must allow {} outside {}: {git_compare:?}",
            png.display(),
            git_root.display()
        );

        let cwd_compare = refuse_repo_png_path(&png, tmp_foo.path());
        assert!(
            cwd_compare.is_ok(),
            "cwd-based compare is wrong: bus screen --png {} from cwd {} must be allowed; refuse_repo_png_path must use the actual git working tree (or allow the path when the start dir is not a git repo): {cwd_compare:?}",
            png.display(),
            tmp_foo.path().display()
        );

        let inside = git_root.join("crates/codegen/xai-grok-pager/src/app/forbidden-screen.png");
        let refused = refuse_repo_png_path(&inside, &git_root);
        assert!(
            refused.is_err(),
            "paths inside the actual git working tree must still be refused, got {refused:?} for {}",
            inside.display()
        );
    }

    /// CLI `--ocr` must rebuild 8×16 from reply rows, not OCR L1 5×7 PNG bytes.
    #[test]
    #[serial_test::serial]
    fn ocr_from_screen_reply_rebuilds_8x16_from_reply_rows_not_l1_five_by_seven_png() {
        let src = include_str!("bus_screen.rs");
        let start = src
            .find("pub(crate) fn ocr_from_screen_reply")
            .expect("ocr_from_screen_reply must exist");
        let rest = src.get(start..).expect("ocr_from_screen_reply rest");
        let end = rest
            .find("\nfn print_screen_reply")
            .expect("print_screen_reply must follow ocr_from_screen_reply");
        let fn_src = rest.get(..end).expect("ocr_from_screen_reply body");
        assert!(
            fn_src.contains("encode_ratatui_buffer_as_png"),
            "ocr_from_screen_reply must encode 8x16 from rebuilt rows, not OCR L1 png_bytes first; got:\n{fn_src}"
        );
        assert!(
            fn_src.contains("ocr_png_bytes_in_memory"),
            "ocr_from_screen_reply must OCR the 8x16 encode via ocr_png_bytes_in_memory; got:\n{fn_src}"
        );

        let tmp = tempfile::tempdir().expect("tempdir");
        let png = tmp.path().join("l1-five-by-seven.png");
        let hello_png =
            encode_ratatui_buffer_as_png(&dark_themed_hello_buffer()).expect("HELLO PNG");
        std::fs::write(&png, &hello_png).expect("write L1 stand-in PNG");

        let (expected_buf, mut reply) = dark_themed_mixed_case_rows();
        let expected_png =
            encode_ratatui_buffer_as_png(&expected_buf).expect("8x16 encode of reply rows");
        reply.png = Some(png.clone());
        reply.ocr = Some("STALE ALL CAPS 0/F/ HELLO".into());

        let filled = ocr_from_screen_reply(true, &reply);
        let filled_text = filled.as_deref().unwrap_or("");
        assert!(
            filled_text.contains("HB-13"),
            "CLI --ocr must recover HB-13 from 8x16 rebuilt rows; got {filled_text:?}"
        );
        assert!(
            filled_text.contains('0'),
            "CLI --ocr must recover digit 0 from 8x16 rebuilt rows; got {filled_text:?}"
        );
        assert!(
            filled_text.contains('5'),
            "CLI --ocr must recover digit 5 from 8x16 rebuilt rows; got {filled_text:?}"
        );
        assert!(
            filled_text.contains('/'),
            "CLI --ocr must recover slash from 8x16 rebuilt rows; got {filled_text:?}"
        );
        let has_mixed_case_word = filled_text.contains("tasks")
            || filled_text.contains("Surmount")
            || filled_text.contains("surmount");
        assert!(
            has_mixed_case_word,
            "CLI --ocr must recover mixed-case from reply rows, not all-caps 5x7 L1 PNG; got {filled_text:?}"
        );
        assert!(
            !compact_letters(filled_text).contains("HELLO"),
            "CLI --ocr must not OCR L1 PNG HELLO when reply rows are present; got {filled_text:?}"
        );
        assert!(
            !filled_text.contains("STALE ALL CAPS"),
            "stale L1 ocr must not win over 8x16 rebuilt rows; got {filled_text:?}"
        );

        let after = std::fs::read(&png).expect("read overwritten PNG");
        assert!(
            after.starts_with(b"\x89PNG\r\n\x1a\n"),
            "overwritten --png must keep PNG magic"
        );
        assert_ne!(
            after, hello_png,
            "CLI --ocr must overwrite L1 5x7 captured PNG with 8x16 encode of reply rows"
        );
        assert_eq!(
            after, expected_png,
            "overwritten --png must be encode_ratatui_buffer_as_png of the rebuilt reply-row Buffer"
        );
    }
}

#[cfg(test)]
#[path = "bus_screen_ocr_fill_tests.rs"]
mod bus_screen_ocr_fill_tests;

#[cfg(test)]
#[path = "bus_screen_ocr_fallback_tests.rs"]
mod bus_screen_ocr_fallback_tests;
