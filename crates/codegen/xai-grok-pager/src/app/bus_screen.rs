//! `grok-oss bus screen` / `grok-oss eyes screen` — last presented TUI grid.
//!
//! Read-only. Does not drain acts. Capture is the stored last presented
//! ratatui buffer (live painted frame), not a Wayland/X11 grab and not
//! `pending_tui_screenshot`. PNG path must be absolute and outside the git
//! working tree.

use anyhow::{Context, Result, bail};
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use serde_json::json;
use std::path::{Path, PathBuf};
use xai_grok_pager_render::tui_screenshot::{
    capture_buffer_to_png_file, encode_ratatui_buffer_as_png,
};
use xai_grok_shell::session_bus::listen::{send_screen_request, send_screen_subagent_request};
use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};
use xai_grok_shell::session_bus::screen::{ScreenRequest, ScreenViewport, refuse_repo_png_path};

/// Run `bus screen` against the session bus. Does not start a PTY.
pub fn run_screen(
    session: Option<&str>,
    ansi: bool,
    png: Option<&Path>,
    subagent: Option<&str>,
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
        let repo = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        if refuse_repo_png_path(png, &repo).is_err() {
            return super::bus_cmd::print_err("png_path");
        }
    }
    if let Some(subagent_id) = subagent {
        if !super::agent_view::subagent_screen::is_valid_subagent_id(subagent_id) {
            return super::bus_cmd::print_err("invalid_subagent");
        }
        let request = ScreenRequest {
            ansi,
            png: png.map(Path::to_path_buf),
            subagent: Some(subagent_id.to_owned()),
        };
        return match send_screen_subagent_request(&xdg, &session_id, &request) {
            Ok(reply) => print_screen_reply(
                reply.width,
                reply.height,
                &reply.rows,
                reply.ansi.as_deref(),
                ansi,
                reply.png.as_deref(),
                reply.subagent.as_deref(),
            ),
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
        return print_screen_from_buffer(&buffer, ansi, png);
    }
    let request = ScreenRequest {
        ansi,
        png: png.map(Path::to_path_buf),
        subagent: None,
    };
    match send_screen_request(&xdg, &session_id, &request) {
        Ok(reply) => print_screen_reply(
            reply.width,
            reply.height,
            &reply.rows,
            reply.ansi.as_deref(),
            ansi,
            reply.png.as_deref(),
            None,
        ),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            super::bus_cmd::print_err(&err.to_string())
        }
        Err(_) => super::bus_cmd::print_err("no_session"),
    }
}

fn print_screen_from_buffer(buffer: &Buffer, ansi: bool, png: Option<&Path>) -> Result<()> {
    let viewport = viewport_from_buffer(buffer);
    let png_written = if let Some(png) = png {
        let repo = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let path = match refuse_repo_png_path(png, &repo) {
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
    )
}

fn print_screen_reply(
    width: u16,
    height: u16,
    rows: &[String],
    stored_ansi: Option<&str>,
    want_ansi: bool,
    png: Option<&Path>,
    subagent: Option<&str>,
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
/// Rows and ANSI only. PNG encode is not on this path (G8 midstream shares the paint loop).
pub(crate) fn viewport_from_buffer(buffer: &Buffer) -> ScreenViewport {
    viewport_from_buffer_inner(buffer, false)
}

/// Same grid as [`viewport_from_buffer`], plus `encode_ratatui_buffer_as_png` of `buffer`.
/// Use on explicit publish and the off-loop encode worker, not after every `app.draw`.
pub(crate) fn viewport_from_buffer_with_png(buffer: &Buffer) -> ScreenViewport {
    viewport_from_buffer_inner(buffer, true)
}

fn viewport_from_buffer_inner(buffer: &Buffer, encode_png: bool) -> ScreenViewport {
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
