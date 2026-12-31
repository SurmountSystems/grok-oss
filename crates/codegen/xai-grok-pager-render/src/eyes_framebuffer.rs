//! In-memory RGB framebuffer of this TUI. No PNG file is written.

use ratatui::buffer::Buffer;
use ratatui::style::Color;
use xai_grok_eyes_ocr::eyes_framebuffer::{fill_rect, paint_glyph_scaled};

use crate::render::color::resolve_to_rgb;

pub use xai_grok_eyes_ocr::eyes_framebuffer::{
    CELL_PX_H, CELL_PX_W, EyesFramebufferError, FIXTURE_OCR_TEXT, RgbFramebuffer, hello_fixture_rgb,
};

/// Encode a ratatui [`Buffer`] as in-memory RGB8. Does not write a file.
pub fn ratatui_buffer_to_rgb(buffer: &Buffer) -> Result<RgbFramebuffer, EyesFramebufferError> {
    let area = buffer.area;
    if area.width == 0 || area.height == 0 {
        return Err(EyesFramebufferError::EmptyBuffer);
    }

    let img_w = u32::from(area.width) * CELL_PX_W;
    let img_h = u32::from(area.height) * CELL_PX_H;
    let mut pixels = vec![0u8; (img_w * img_h * 3) as usize];

    let default_bg = (10, 10, 10);
    let default_fg = (220, 220, 220);

    for row in 0..area.height {
        for col in 0..area.width {
            let cell = &buffer[(area.x + col, area.y + row)];
            let bg = resolve_to_rgb(cell.bg).unwrap_or(default_bg);
            let fg = resolve_to_rgb(cell.fg).unwrap_or(default_fg);
            let (bg, fg) = match (cell.bg, cell.fg) {
                (Color::Reset, Color::Reset) => (default_bg, default_fg),
                (Color::Reset, _) => (default_bg, fg),
                (_, Color::Reset) => (bg, default_fg),
                _ => (bg, fg),
            };

            let origin_x = u32::from(col) * CELL_PX_W;
            let origin_y = u32::from(row) * CELL_PX_H;
            fill_rect(
                &mut pixels,
                img_w,
                origin_x,
                origin_y,
                CELL_PX_W,
                CELL_PX_H,
                bg,
            );

            let symbol = cell.symbol();
            if has_visible_ink(symbol) {
                paint_glyph_scaled(
                    &mut pixels,
                    img_w,
                    origin_x + 1,
                    origin_y + 4,
                    1,
                    symbol.chars().next().unwrap_or('?'),
                    fg,
                );
            }
        }
    }

    Ok(RgbFramebuffer {
        width: img_w,
        height: img_h,
        pixels,
    })
}

fn has_visible_ink(symbol: &str) -> bool {
    let trimmed = symbol.trim();
    if trimmed.is_empty() {
        return false;
    }
    if symbol == "\u{0000}" || symbol.chars().all(|c| c == ' ' || c == '\t') {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn hello_fixture_rgb_is_nonempty_rgb8_without_writing_a_file() {
        let frame = hello_fixture_rgb();
        assert!(frame.width > 0 && frame.height > 0);
        assert_eq!(
            frame.pixels.len(),
            (frame.width * frame.height * 3) as usize
        );
        assert!(
            frame.pixels.iter().any(|b| *b < 255),
            "fixture must contain ink, not only white"
        );
    }

    #[test]
    fn ratatui_buffer_to_rgb_rejects_empty_without_panic() {
        let buf = Buffer::empty(Rect::new(0, 0, 0, 0));
        let err = ratatui_buffer_to_rgb(&buf).expect_err("empty must fail");
        assert!(matches!(err, EyesFramebufferError::EmptyBuffer));
    }

    #[test]
    fn ratatui_buffer_to_rgb_matches_cell_pixel_size() {
        let area = Rect::new(0, 0, 4, 2);
        let mut buf = Buffer::empty(area);
        buf.set_string(
            0,
            0,
            "Hi",
            Style::default()
                .fg(Color::Rgb(255, 255, 255))
                .bg(Color::Rgb(0, 0, 0)),
        );
        let frame = ratatui_buffer_to_rgb(&buf).expect("rgb");
        assert_eq!(frame.width, 4 * CELL_PX_W);
        assert_eq!(frame.height, 2 * CELL_PX_H);
    }
}
