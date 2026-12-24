//! Visible text from a ratatui [`Buffer`]: width, height, and one string per row.
//!
//! Wide-char spacer cells are skipped the way ratatui skip works (empty `symbol()`).
//! Optional ANSI SGR is taken from each cell's fg, bg, and modifier.

use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};

/// One grid of visible text copied out of a [`Buffer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferText {
    pub width: u16,
    pub height: u16,
    pub rows: Vec<String>,
}

/// Convert `buffer` to visible text without ANSI SGR.
pub fn buffer_text(buffer: &Buffer) -> BufferText {
    buffer_text_impl(buffer, false)
}

/// Convert `buffer` to visible text with SGR from each cell's fg, bg, and modifier.
pub fn buffer_text_ansi(buffer: &Buffer) -> BufferText {
    buffer_text_impl(buffer, true)
}

fn buffer_text_impl(buffer: &Buffer, ansi: bool) -> BufferText {
    let area = buffer.area;
    let width = area.width;
    let height = area.height;
    let mut rows = Vec::with_capacity(height as usize);
    for row in 0..height {
        let mut line = String::new();
        let mut active_sgr = String::new();
        for col in 0..width {
            let Some(cell) = cell_at(buffer, area.x + col, area.y + row) else {
                continue;
            };
            // Wide-char spacers leave `symbol()` empty (ratatui skip).
            let symbol = cell.symbol();
            if symbol.is_empty() {
                continue;
            }
            if ansi {
                let sgr = cell_sgr(cell);
                if sgr != active_sgr {
                    if !active_sgr.is_empty() {
                        line.push_str("\x1b[0m");
                    }
                    line.push_str(&sgr);
                    active_sgr = sgr;
                }
            }
            line.push_str(symbol);
        }
        if ansi && !active_sgr.is_empty() {
            line.push_str("\x1b[0m");
        }
        rows.push(line);
    }
    BufferText {
        width,
        height,
        rows,
    }
}

fn cell_at(buffer: &Buffer, x: u16, y: u16) -> Option<&Cell> {
    let area = buffer.area;
    if x < area.x || y < area.y {
        return None;
    }
    let col = usize::from(x - area.x);
    let row = usize::from(y - area.y);
    let width = usize::from(area.width);
    let height = usize::from(area.height);
    if col >= width || row >= height {
        return None;
    }
    let idx = row.saturating_mul(width).saturating_add(col);
    buffer.content.get(idx)
}

fn cell_sgr(cell: &Cell) -> String {
    let mut codes: Vec<u8> = Vec::new();
    push_modifier_sgr(&mut codes, cell.modifier);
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

fn push_modifier_sgr(codes: &mut Vec<u8>, modifier: Modifier) {
    if modifier.contains(Modifier::BOLD) {
        codes.push(1);
    }
    if modifier.contains(Modifier::DIM) {
        codes.push(2);
    }
    if modifier.contains(Modifier::ITALIC) {
        codes.push(3);
    }
    if modifier.contains(Modifier::UNDERLINED) {
        codes.push(4);
    }
    if modifier.contains(Modifier::SLOW_BLINK) {
        codes.push(5);
    }
    if modifier.contains(Modifier::RAPID_BLINK) {
        codes.push(6);
    }
    if modifier.contains(Modifier::REVERSED) {
        codes.push(7);
    }
    if modifier.contains(Modifier::HIDDEN) {
        codes.push(8);
    }
    if modifier.contains(Modifier::CROSSED_OUT) {
        codes.push(9);
    }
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
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn buffer_text_grid_keeps_overlay_and_dock_glyphs() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 24, 3));
        buf.set_string(0, 0, "[↗]", Style::default());
        buf.set_string(0, 1, "Isolated Preview", Style::default());
        let text = buffer_text(&buf);
        assert_eq!(text.width, 24);
        assert_eq!(text.height, 3);
        assert_eq!(text.rows.len(), 3);
        let overlay = text.rows.first().expect("overlay row");
        assert!(
            overlay.contains("[↗]"),
            "overlay glyphs must survive: {overlay:?}"
        );
        let dock = text.rows.get(1).expect("dock row");
        assert!(
            dock.contains("Isolated Preview"),
            "dock glyphs must survive: {dock:?}"
        );
    }
}
