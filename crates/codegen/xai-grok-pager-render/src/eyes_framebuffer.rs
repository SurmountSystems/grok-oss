//! In-memory RGB framebuffer of this TUI. No PNG file is written.

use ratatui::buffer::Buffer;
use ratatui::style::Color;

use crate::render::color::resolve_to_rgb;

/// Pixel width of one terminal cell. Matches [`crate::tui_screenshot`].
pub const CELL_PX_W: u32 = 8;
/// Pixel height of one terminal cell. Matches [`crate::tui_screenshot`].
pub const CELL_PX_H: u32 = 16;

/// RGB8 pixels plus size. Bytes are packed `width * height * 3`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RgbFramebuffer {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbFramebuffer {
    /// Bytes per pixel (RGB8).
    pub const BYTES_PER_PIXEL: i32 = 3;

    /// Row stride in bytes.
    pub fn bytes_per_line(&self) -> i32 {
        i32::try_from(self.width.saturating_mul(3)).unwrap_or(i32::MAX)
    }

    pub fn width_i32(&self) -> Result<i32, EyesFramebufferError> {
        i32::try_from(self.width).map_err(|_| EyesFramebufferError::EmptyBuffer)
    }

    pub fn height_i32(&self) -> Result<i32, EyesFramebufferError> {
        i32::try_from(self.height).map_err(|_| EyesFramebufferError::EmptyBuffer)
    }
}

/// Errors from building an in-memory RGB frame.
#[derive(Debug)]
pub enum EyesFramebufferError {
    EmptyBuffer,
}

impl std::fmt::Display for EyesFramebufferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyBuffer => write!(f, "terminal buffer is empty (no cells to capture)"),
        }
    }
}

impl std::error::Error for EyesFramebufferError {}

/// Known OCR fixture string painted by [`hello_fixture_rgb`].
pub const FIXTURE_OCR_TEXT: &str = "HELLO";

/// Paint a large high-contrast `HELLO` in RGB8. Used as the named OCR fixture.
pub fn hello_fixture_rgb() -> RgbFramebuffer {
    // Scale and pad are large enough that Tesseract 5.5.5 LSTM keeps the
    // trailing O. A 16px cell with 32px pad OCR'd as HELL after 0.6.0.
    const SCALE: u32 = 32;
    const PAD: u32 = 96;
    const GAP: u32 = 32;
    let letters = ['H', 'E', 'L', 'L', 'O'];
    let glyph_w = 5 * SCALE;
    let glyph_h = 7 * SCALE;
    let n = letters.len() as u32;
    let width = PAD * 2 + n * glyph_w + (n.saturating_sub(1)) * GAP;
    let height = PAD * 2 + glyph_h;
    let mut pixels = vec![255u8; (width * height * 3) as usize];
    let stroke = SCALE / 8;
    for (i, ch) in letters.iter().copied().enumerate() {
        let origin_x = PAD + i as u32 * (glyph_w + GAP);
        for dx in [0, stroke] {
            for dy in [0, stroke] {
                paint_glyph_scaled(
                    &mut pixels,
                    width,
                    origin_x + dx,
                    PAD + dy,
                    SCALE,
                    ch,
                    (0, 0, 0),
                );
            }
        }
    }
    RgbFramebuffer {
        width,
        height,
        pixels,
    }
}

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

fn fill_rect(pixels: &mut [u8], img_w: u32, x0: u32, y0: u32, w: u32, h: u32, rgb: (u8, u8, u8)) {
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            put_pixel(pixels, img_w, x, y, rgb);
        }
    }
}

fn put_pixel(pixels: &mut [u8], img_w: u32, x: u32, y: u32, rgb: (u8, u8, u8)) {
    let i = ((y * img_w + x) * 3) as usize;
    if let Some(r) = pixels.get_mut(i) {
        *r = rgb.0;
    }
    if let Some(g) = pixels.get_mut(i.saturating_add(1)) {
        *g = rgb.1;
    }
    if let Some(b) = pixels.get_mut(i.saturating_add(2)) {
        *b = rgb.2;
    }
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

fn paint_glyph_scaled(
    pixels: &mut [u8],
    img_w: u32,
    origin_x: u32,
    origin_y: u32,
    scale: u32,
    ch: char,
    fg: (u8, u8, u8),
) {
    let rows = glyph_5x7(ch);
    let scale = scale.max(1);
    for (row, bits) in rows.iter().enumerate() {
        for col in 0..5u32 {
            if bits & (1 << (4 - col)) != 0 {
                fill_rect(
                    pixels,
                    img_w,
                    origin_x + col * scale,
                    origin_y + row as u32 * scale,
                    scale,
                    scale,
                    fg,
                );
            }
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0; 7],
        'H' | 'h' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'E' | 'e' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'L' | 'l' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'O' | 'o' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'A' | 'a' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' | 'b' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' | 'c' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' | 'd' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'F' | 'f' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' | 'g' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'I' | 'i' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' | 'j' => [0x01, 0x01, 0x01, 0x01, 0x11, 0x11, 0x0E],
        'K' | 'k' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'M' | 'm' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' | 'n' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'P' | 'p' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' | 'q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' | 'r' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' | 's' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' | 't' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' | 'u' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' | 'v' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' | 'w' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' | 'x' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' | 'y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' | 'z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1F, 0x01, 0x02, 0x06, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        _ => [0x00, 0x0E, 0x0E, 0x0E, 0x0E, 0x0E, 0x00],
    }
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
