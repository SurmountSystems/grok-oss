//! Read-only session-bus `screen` request: viewport size, rows, optional ANSI, PNG, OCR.
//!
//! `screen` does not need `[bus] allow_act`. It must not drain acts and must not grab
//! Wayland/X11. PNG output is an absolute path outside the git working tree.
//! `--ocr` is in-memory text from the published viewport, not a system tesseract binary.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::session_bus::config::load_bus_config;

pub use grok_session_bus_wire::screen_wire::{
    PNG_MAGIC, SCREEN_OK, ScreenError, ScreenReply, ScreenRequest, ScreenViewport,
    encode_screen_ok_toon, encode_screen_request_toon, git_working_tree_root, refuse_repo_png_path,
    screen_reply_from_toon_fields,
};

fn encode_rgb8_png(pixels: &[u8], w: u32, h: u32) -> Result<Vec<u8>, ScreenError> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    encoder
        .write_image(pixels, w, h, ExtendedColorType::Rgb8)
        .map_err(|err| ScreenError::PngWrite(io::Error::new(io::ErrorKind::InvalidData, err)))?;
    Ok(out)
}

/// Prefer PNG bytes encoded from the published ratatui Buffer on the TUI side.
/// Never a solid gray `vec![10u8; len]` rectangle.
fn encode_viewport_png_bytes(viewport: &ScreenViewport) -> Result<Vec<u8>, ScreenError> {
    if let Some(bytes) = viewport.png_bytes.as_ref() {
        if bytes.starts_with(PNG_MAGIC) && bytes.len() > PNG_MAGIC.len() {
            return Ok(bytes.clone());
        }
    }
    encode_viewport_rows_as_png(viewport)
}

/// Fallback when the TUI has not stored Buffer PNG bytes: paint 8×16 glyphs
/// (tui_screenshot `glyph_8x16` atlas). Not identical 4×8 occupied-cell bars.
pub fn encode_viewport_rows_as_png(viewport: &ScreenViewport) -> Result<Vec<u8>, ScreenError> {
    const CELL_W: u32 = 8;
    const CELL_H: u32 = 16;
    let cols = u32::from(viewport.width.max(1));
    let rows_n = u32::from(viewport.height.max(1));
    let w = cols.saturating_mul(CELL_W);
    let h = rows_n.saturating_mul(CELL_H);
    let mut pixels = vec![10u8; (w as usize).saturating_mul(h as usize).saturating_mul(3)];
    let fg = (220u8, 220u8, 220u8);
    for (row_i, line) in viewport.rows.iter().enumerate() {
        let row_i = row_i as u32;
        if row_i >= rows_n {
            break;
        }
        for (col_i, ch) in line.chars().enumerate() {
            let col_i = col_i as u32;
            if col_i >= cols {
                break;
            }
            if ch.is_whitespace() {
                continue;
            }
            let origin_x = col_i.saturating_mul(CELL_W);
            let origin_y = row_i.saturating_mul(CELL_H);
            paint_glyph_ink(&mut pixels, w, origin_x, origin_y, ch, fg);
        }
    }
    encode_rgb8_png(&pixels, w, h)
}

/// Paint an 8×16 bitmap for `ch` inside the cell (MSB is the left pixel).
fn paint_glyph_ink(
    pixels: &mut [u8],
    img_w: u32,
    origin_x: u32,
    origin_y: u32,
    ch: char,
    fg: (u8, u8, u8),
) {
    let rows = glyph_8x16(ch);
    for (row, bits) in rows.iter().enumerate() {
        let y = origin_y.saturating_add(u32::try_from(row).unwrap_or(0));
        for col in 0..8u32 {
            let bit = 1u8.checked_shl(7u32.saturating_sub(col)).unwrap_or(0);
            if bits & bit == 0 {
                continue;
            }
            let x = origin_x.saturating_add(col);
            let i = (y.saturating_mul(img_w).saturating_add(x).saturating_mul(3)) as usize;
            if let Some(pixel) = pixels.get_mut(i..i.saturating_add(3)) {
                pixel.copy_from_slice(&[fg.0, fg.1, fg.2]);
            }
        }
    }
}

/// 8×16 bitmap, MSB-left. Caps sit high; lowercase uses x-height and descenders.
/// Unknown glyphs get a hollow outline, not a filled mid-block.
/// Copied from pager-render tui_screenshot. This crate does not depend on it.
fn glyph_8x16(ch: char) -> [u8; 16] {
    match ch {
        ' ' | '\u{00A0}' => [0; 16],
        '!' => [
            0x00, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '"' => [
            0x00, 0x66, 0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '#' => [
            0x00, 0x00, 0x24, 0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x24, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '$' => [
            0x00, 0x10, 0x3C, 0x56, 0x50, 0x50, 0x3C, 0x16, 0x16, 0x56, 0x3C, 0x10, 0x00, 0x00,
            0x00, 0x00,
        ],
        '%' => [
            0x00, 0x62, 0x66, 0x0C, 0x0C, 0x18, 0x18, 0x30, 0x30, 0x66, 0x46, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '&' => [
            0x00, 0x00, 0x38, 0x6C, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '\'' => [
            0x00, 0x18, 0x18, 0x18, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '(' => [
            0x00, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00, 0x00,
            0x00, 0x00,
        ],
        ')' => [
            0x00, 0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00, 0x00,
            0x00, 0x00,
        ],
        '*' => [
            0x00, 0x00, 0x00, 0x24, 0x18, 0x7E, 0x18, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '+' => [
            0x00, 0x00, 0x00, 0x18, 0x18, 0x7E, 0x7E, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        ',' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x10, 0x30, 0x00,
            0x00, 0x00,
        ],
        '-' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '.' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '/' => [
            0x03, 0x03, 0x06, 0x06, 0x0C, 0x0C, 0x18, 0x18, 0x30, 0x30, 0x60, 0x60, 0xC0, 0xC0,
            0x00, 0x00,
        ],
        '0' => [
            0x00, 0x00, 0x1C, 0x36, 0x63, 0x63, 0x63, 0x63, 0x63, 0x36, 0x1C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '1' => [
            0x00, 0x00, 0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '2' => [
            0x00, 0x00, 0x3C, 0x66, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x60, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '3' => [
            0x00, 0x00, 0x3C, 0x66, 0x06, 0x06, 0x1C, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '4' => [
            0x00, 0x00, 0x0C, 0x1C, 0x3C, 0x6C, 0xCC, 0xFE, 0x0C, 0x0C, 0x0C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '5' => [
            0x00, 0x00, 0x7E, 0x60, 0x60, 0x7C, 0x06, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '6' => [
            0x00, 0x00, 0x1C, 0x30, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '7' => [
            0x00, 0x00, 0x7E, 0x06, 0x0C, 0x0C, 0x18, 0x18, 0x30, 0x30, 0x30, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '8' => [
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '9' => [
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x18, 0x70, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        ':' => [
            0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        ';' => [
            0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x10, 0x30, 0x00, 0x00,
            0x00, 0x00,
        ],
        '<' => [
            0x00, 0x00, 0x00, 0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '=' => [
            0x00, 0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '>' => [
            0x00, 0x00, 0x00, 0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '?' => [
            0x00, 0x00, 0x3C, 0x66, 0x06, 0x0C, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '@' => [
            0x00, 0x00, 0x3C, 0x66, 0x6E, 0x6A, 0x6A, 0x6E, 0x60, 0x62, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'A' => [
            0x00, 0x00, 0x18, 0x3C, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'B' => [
            0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'C' => [
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'D' => [
            0x00, 0x00, 0xFC, 0x66, 0x63, 0x63, 0x63, 0x63, 0x63, 0x66, 0xFC, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'E' => [
            0x00, 0x00, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'F' => [
            0x00, 0x00, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x60, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'G' => [
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x6E, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'H' => [
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'I' => [
            0x00, 0x00, 0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'J' => [
            0x00, 0x00, 0x1E, 0x06, 0x06, 0x06, 0x06, 0x06, 0x66, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'K' => [
            0x00, 0x00, 0x66, 0x6C, 0x78, 0x70, 0x70, 0x78, 0x6C, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'L' => [
            0x00, 0x00, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'M' => [
            0x00, 0x00, 0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x63, 0x63, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'N' => [
            0x00, 0x00, 0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'O' => [
            0x00, 0x00, 0x3C, 0x66, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'P' => [
            0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x60, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'Q' => [
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x76, 0x6C, 0x36, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'R' => [
            0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x78, 0x6C, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'S' => [
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x3C, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'T' => [
            0x00, 0x00, 0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'U' => [
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'V' => [
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x3C, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'W' => [
            0x00, 0x00, 0x63, 0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x63, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'X' => [
            0x00, 0x00, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'Y' => [
            0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'Z' => [
            0x00, 0x00, 0x7E, 0x06, 0x0C, 0x18, 0x18, 0x30, 0x60, 0x60, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '[' => [
            0x00, 0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '\\' => [
            0xC0, 0xC0, 0x60, 0x60, 0x30, 0x30, 0x18, 0x18, 0x0C, 0x0C, 0x06, 0x06, 0x03, 0x03,
            0x00, 0x00,
        ],
        ']' => [
            0x00, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '^' => [
            0x00, 0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '_' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xFF, 0x00,
        ],
        '`' => [
            0x00, 0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'a' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x66, 0x3E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'b' => [
            0x00, 0x60, 0x60, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'c' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'd' => [
            0x00, 0x06, 0x06, 0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'e' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x62, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'f' => [
            0x00, 0x00, 0x1C, 0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'g' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x66, 0x3C,
            0x00, 0x00,
        ],
        'h' => [
            0x00, 0x60, 0x60, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'i' => [
            0x00, 0x00, 0x18, 0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'j' => [
            0x00, 0x00, 0x0C, 0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x6C, 0x38,
            0x00, 0x00,
        ],
        'k' => [
            0x00, 0x60, 0x60, 0x60, 0x60, 0x66, 0x6C, 0x78, 0x78, 0x6C, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'l' => [
            0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'm' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x76, 0x7F, 0x6B, 0x6B, 0x63, 0x63, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'n' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'o' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'p' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60,
            0x00, 0x00,
        ],
        'q' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x06,
            0x00, 0x00,
        ],
        'r' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x6C, 0x76, 0x60, 0x60, 0x60, 0x60, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        's' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        't' => [
            0x00, 0x00, 0x00, 0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x32, 0x1C, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'u' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'v' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'w' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x63, 0x63, 0x6B, 0x7F, 0x36, 0x36, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'x' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x66, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'y' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x66, 0x3C,
            0x00, 0x00,
        ],
        'z' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '{' => [
            0x00, 0x0E, 0x18, 0x18, 0x18, 0x18, 0x70, 0x18, 0x18, 0x18, 0x18, 0x0E, 0x00, 0x00,
            0x00, 0x00,
        ],
        '|' | '│' | '┃' => [
            0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18,
            0x18, 0x18,
        ],
        '}' => [
            0x00, 0x70, 0x18, 0x18, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x18, 0x18, 0x70, 0x00, 0x00,
            0x00, 0x00,
        ],
        '~' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x32, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '─' | '━' | '—' | '–' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '┌' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18,
            0x18, 0x18,
        ],
        '┐' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF8, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18,
            0x18, 0x18,
        ],
        '└' => [
            0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '┘' => [
            0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '█' => [0xFF; 16],
        '▀' => [
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '▄' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF,
        ],
        '·' | '•' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '…' => [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xAA, 0xAA, 0x00, 0x00,
            0x00, 0x00,
        ],
        '◉' | '●' | '○' => [
            0x00, 0x00, 0x18, 0x3C, 0x7E, 0x66, 0x66, 0x7E, 0x3C, 0x18, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '◆' => [
            0x00, 0x00, 0x18, 0x3C, 0x7E, 0xFF, 0x7E, 0x3C, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '\u{29C9}' => [
            0x00, 0x00, 0x78, 0x48, 0x48, 0x4F, 0x49, 0x49, 0x79, 0x09, 0x09, 0x0F, 0x00, 0x00,
            0x00, 0x00,
        ],
        '▾' => [
            0x00, 0x00, 0x00, 0x7E, 0x7E, 0x3C, 0x3C, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '❯' => [
            0x00, 0x00, 0x20, 0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x20, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '⁙' => [
            0x00, 0x00, 0x24, 0x00, 0x18, 0x00, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        _ => unknown_glyph(ch),
    }
}

fn unknown_glyph(ch: char) -> [u8; 16] {
    let n = ch as u32;
    let mix = |base: u8, bits: u8| base | (bits & 0x7E);
    [
        0xFF,
        0x81,
        0x81,
        mix(0x81, n as u8),
        0x81,
        0x81,
        0x81,
        mix(0x81, (n >> 8) as u8),
        0x81,
        0x81,
        0x81,
        mix(0x81, (n >> 4) as u8),
        0x81,
        0x81,
        0x81,
        0xFF,
    ]
}

/// Encode the viewport as PNG bytes. Same PNG magic as tui_screenshot.rs:30.
pub fn encode_viewport_as_png(viewport: &ScreenViewport) -> Result<Vec<u8>, ScreenError> {
    encode_viewport_png_bytes(viewport)
}

/// Hash of the presented grid. Width, height, and rows only; PNG/OCR bytes do not change the generation.
#[must_use]
pub fn viewport_buffer_generation(viewport: &ScreenViewport) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    viewport.width.hash(&mut hasher);
    viewport.height.hash(&mut hasher);
    viewport.rows.hash(&mut hasher);
    hasher.finish()
}

/// Write a PNG of `viewport` to `path`. Path must already have passed [`refuse_repo_png_path`].
pub fn capture_viewport_to_png_file(
    viewport: &ScreenViewport,
    path: &Path,
) -> Result<PathBuf, ScreenError> {
    let bytes = encode_viewport_png_bytes(viewport)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(ScreenError::PngWrite)?;
    }
    std::fs::write(path, &bytes).map_err(ScreenError::PngWrite)?;
    Ok(path.to_path_buf())
}

/// Read-only snapshot. Does not consult `[bus] allow_act`. Does not drain acts.
pub fn screen_snapshot(
    repo_root: &Path,
    request: &ScreenRequest,
    viewport: &ScreenViewport,
) -> Result<ScreenReply, ScreenError> {
    let mut reply = ScreenReply {
        width: viewport.width,
        height: viewport.height,
        rows: viewport.rows.clone(),
        ansi: None,
        png: None,
        subagent: request.subagent.clone(),
        ocr: None,
    };
    if request.ansi {
        reply.ansi = Some(
            viewport
                .ansi
                .clone()
                .unwrap_or_else(|| viewport.rows.join("\n")),
        );
    }
    if let Some(png) = request.png.as_ref() {
        let path = refuse_repo_png_path(png, repo_root)?;
        capture_viewport_to_png_file(viewport, &path)?;
        reply.png = Some(path);
    }
    if request.ocr {
        reply.ocr = viewport.ocr.clone();
    }
    Ok(reply)
}

/// `grok-oss bus screen`. Read method. Does not need `[bus] allow_act`.
pub fn screen_reply(
    grok_home: &Path,
    repo_root: &Path,
    request: &ScreenRequest,
    viewport: &ScreenViewport,
) -> Result<ScreenReply, ScreenError> {
    let cfg = load_bus_config(grok_home);
    let _allow_act = cfg.allow_act;
    let _readonly = cfg.readonly;
    screen_snapshot(repo_root, request, viewport)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toon_field<'a>(toon: &'a str, key: &str) -> Option<&'a str> {
        for line in toon.lines() {
            let line = line.trim();
            let Some((found, value)) = line.split_once(':') else {
                continue;
            };
            if found.trim() == key {
                return Some(value.trim());
            }
        }
        None
    }

    const CONTRACT: &str = "bus screen is a read method and does not need [bus] allow_act";

    fn unique_grok_home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-screen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir temp GROK_HOME");
        dir
    }

    fn write_act_disabled_config(grok_home: &Path) {
        std::fs::write(
            grok_home.join("config.toml"),
            "[bus]\nallow_act = false\nallow_approve = false\nreadonly = true\n",
        )
        .expect("write temp GROK_HOME config.toml");
    }

    fn sample_viewport() -> ScreenViewport {
        ScreenViewport {
            width: 8,
            height: 2,
            rows: vec!["screen".into(), String::new()],
            ansi: None,
            png_bytes: None,
            ocr: None,
        }
    }

    fn png_is_solid_rgb(bytes: &[u8], rgb: [u8; 3]) -> bool {
        let img = image::load_from_memory(bytes).expect("decode png");
        img.to_rgb8().pixels().all(|pixel| pixel.0 == rgb)
    }

    /// Occupied-cell fallback was a 4×8 gray bar at offset (2, 4) inside 8×16.
    fn four_by_eight_bar_mask() -> [u8; 16] {
        [
            0x00, 0x00, 0x00, 0x00, 0x3C, 0x3C, 0x3C, 0x3C, 0x3C, 0x3C, 0x3C, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ]
    }

    fn decode_png_rgb(png: &[u8]) -> image::RgbImage {
        image::load_from_memory(png)
            .expect("decode fallback png")
            .to_rgb8()
    }

    fn cell_mask(img: &image::RgbImage, col: u32, row: u32) -> [u8; 16] {
        const CELL_W: u32 = 8;
        const CELL_H: u32 = 16;
        const INK_MIN: u8 = 64;
        let origin_x = col.saturating_mul(CELL_W);
        let origin_y = row.saturating_mul(CELL_H);
        let mut mask = [0u8; 16];
        for y in 0..CELL_H {
            let mut bits = 0u8;
            for x in 0..CELL_W {
                let px = origin_x.saturating_add(x);
                let py = origin_y.saturating_add(y);
                if px >= img.width() || py >= img.height() {
                    continue;
                }
                let pixel = img.get_pixel(px, py);
                let bright = pixel.0.iter().copied().max().unwrap_or(0);
                if bright >= INK_MIN {
                    bits |= 1u8.checked_shl(7u32.saturating_sub(x)).unwrap_or(0);
                }
            }
            let Some(slot) = mask.get_mut(usize::try_from(y).unwrap_or(usize::MAX)) else {
                continue;
            };
            *slot = bits;
        }
        mask
    }

    fn ink_row_span(mask: &[u8; 16]) -> u32 {
        let first = mask.iter().position(|bits| *bits != 0);
        let last = mask.iter().rposition(|bits| *bits != 0);
        match (first, last) {
            (Some(a), Some(b)) => u32::try_from(b.saturating_sub(a).saturating_add(1)).unwrap_or(0),
            _ => 0,
        }
    }

    fn ink_count(mask: &[u8; 16]) -> u32 {
        mask.iter().map(|bits| bits.count_ones()).sum()
    }

    #[test]
    fn bus_screen_is_read_only_without_allow_act() {
        let grok_home = unique_grok_home();
        write_act_disabled_config(&grok_home);
        let cfg = load_bus_config(&grok_home);
        assert!(
            !cfg.allow_act && !cfg.allow_approve && cfg.readonly,
            "{CONTRACT}: fixture must leave act off"
        );
        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let reply = screen_reply(
            &grok_home,
            &repo_root,
            &ScreenRequest::default(),
            &sample_viewport(),
        )
        .expect("screen with allow_act = false");
        let toon = encode_screen_ok_toon(&reply);
        assert_eq!(
            toon_field(&toon, "ok"),
            Some(SCREEN_OK),
            "{CONTRACT}: allow_act = false still returns ok: screen"
        );
        assert_eq!(toon_field(&toon, "v"), Some("1"), "{CONTRACT}");
        assert_eq!(toon_field(&toon, "width"), Some("8"), "{CONTRACT}");
        assert_eq!(toon_field(&toon, "height"), Some("2"), "{CONTRACT}");
        let _ = std::fs::remove_dir_all(&grok_home);
    }

    #[test]
    fn bus_screen_png_magic_when_path_requested() {
        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let path =
            std::env::temp_dir().join(format!("grok-oss-bus-screen-{}.png", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let request = ScreenRequest {
            ansi: false,
            png: Some(path.clone()),
            subagent: None,
            ocr: false,
        };
        let encoded = encode_viewport_as_png(&sample_viewport()).expect("encode png bytes");
        assert!(
            encoded.starts_with(PNG_MAGIC),
            "in-memory PNG must start with PNG_MAGIC from tui_screenshot.rs:30"
        );
        assert!(
            !png_is_solid_rgb(&encoded, [10, 10, 10]),
            "PNG must encode viewport cells, not a solid gray rectangle (vec![10u8; len])"
        );
        let reply = screen_snapshot(&repo_root, &request, &sample_viewport())
            .expect("write png outside repo");
        assert_eq!(reply.png.as_deref(), Some(path.as_path()));
        let bytes = std::fs::read(&path).expect("read written png");
        let _ = std::fs::remove_file(&path);
        assert!(
            bytes.starts_with(PNG_MAGIC),
            "PNG written to a path outside the git working tree must start with PNG_MAGIC from tui_screenshot.rs:30"
        );
        assert!(
            !png_is_solid_rgb(&bytes, [10, 10, 10]),
            "written PNG must encode viewport cells, not a solid gray rectangle (vec![10u8; len])"
        );
    }

    #[test]
    fn bus_screen_fallback_png_paints_8x16_glyphs_not_identical_bars() {
        let text = "Aa0/5";
        let width = u16::try_from(text.chars().count()).expect("width");
        let viewport = ScreenViewport {
            width,
            height: 1,
            rows: vec![text.into()],
            ansi: None,
            png_bytes: None,
            ocr: None,
        };
        let rows_before = viewport.rows.clone();
        let png = encode_viewport_as_png(&viewport).expect("fallback png");
        assert!(
            png.starts_with(PNG_MAGIC),
            "fallback PNG must start with PNG_MAGIC"
        );
        let img = decode_png_rgb(&png);
        assert_eq!(
            (img.width(), img.height()),
            (u32::from(width).saturating_mul(8), 16),
            "one 8x16 cell per character"
        );

        let bar = four_by_eight_bar_mask();
        let a_upper = cell_mask(&img, 0, 0);
        let a_lower = cell_mask(&img, 1, 0);
        let zero = cell_mask(&img, 2, 0);
        let slash = cell_mask(&img, 3, 0);
        let five = cell_mask(&img, 4, 0);

        assert_ne!(
            a_upper, a_lower,
            "fallback PNG must distinguish A from a; identical 4x8 bars are the live sudax-eyes miss"
        );
        assert_ne!(zero, five, "fallback PNG must distinguish digit 0 from 5");
        assert_ne!(a_upper, bar, "A must not be the 4x8 occupied-cell bar");
        assert_ne!(a_lower, bar, "a must not be the 4x8 occupied-cell bar");
        assert_ne!(zero, bar, "0 must not be the 4x8 occupied-cell bar");
        assert_ne!(slash, bar, "slash must not be the 4x8 occupied-cell bar");
        assert_ne!(five, bar, "5 must not be the 4x8 occupied-cell bar");
        assert!(
            ink_count(&slash) >= 8,
            "slash must keep ink, count={}",
            ink_count(&slash)
        );
        assert!(
            ink_row_span(&slash) >= 12,
            "slash must span most of the 8x16 cell, span={}",
            ink_row_span(&slash)
        );
        assert!(
            ink_count(&a_lower) >= 8,
            "lowercase a must keep real ink, count={}",
            ink_count(&a_lower)
        );

        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let reply = screen_snapshot(&repo_root, &ScreenRequest::default(), &viewport)
            .expect("snapshot without png path");
        assert_eq!(
            reply.rows, rows_before,
            "bus rows text must stay the cell symbols, not PNG pixels"
        );
    }

    #[test]
    fn bus_screen_ocr_works_with_subagent_child_session() {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("ocr".into(), "true".into());
        fields.insert("subagent".into(), "l3-child".into());
        fields.insert("ansi".into(), "true".into());
        let parsed = ScreenRequest::from_toon_fields(&fields);
        assert!(
            parsed.ocr,
            "ScreenRequest.from_toon_fields must parse ocr: true"
        );
        assert_eq!(parsed.subagent.as_deref(), Some("l3-child"));
        assert!(parsed.ansi);

        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let request = ScreenRequest {
            ansi: false,
            png: None,
            subagent: Some("l3-child".into()),
            ocr: true,
        };
        let mut viewport = sample_viewport();
        viewport.ocr = Some("HELLO".into());
        let reply = screen_snapshot(&repo_root, &request, &viewport)
            .expect("screen --ocr --subagent l3-child");
        assert_eq!(reply.subagent.as_deref(), Some("l3-child"));
        assert_eq!(
            reply.ocr.as_deref(),
            Some("HELLO"),
            "ScreenReply.ocr must copy viewport OCR for a child session"
        );
    }

    #[test]
    fn screen_ocr_combines_with_png_and_ansi_flags_and_returns_ocr_in_toon_and_json() {
        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let path = std::env::temp_dir().join(format!(
            "grok-oss-bus-screen-ocr-combine-{}.png",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let request = ScreenRequest {
            ansi: true,
            png: Some(path.clone()),
            subagent: Some("l3-child".into()),
            ocr: true,
        };
        assert!(request.ocr);
        assert!(request.ansi);
        assert_eq!(request.png.as_deref(), Some(path.as_path()));
        assert_eq!(request.subagent.as_deref(), Some("l3-child"));

        let mut viewport = sample_viewport();
        viewport.ansi = Some("HELLO".into());
        viewport.ocr = Some("HELLO".into());
        viewport.png_bytes = Some(encode_viewport_as_png(&sample_viewport()).expect("png bytes"));
        let reply = screen_snapshot(&repo_root, &request, &viewport)
            .expect("screen --ocr --png --ansi --subagent");
        assert_eq!(reply.ocr.as_deref(), Some("HELLO"));
        assert_eq!(reply.ansi.as_deref(), Some("HELLO"));
        assert_eq!(reply.png.as_deref(), Some(path.as_path()));
        assert_eq!(reply.subagent.as_deref(), Some("l3-child"));

        let toon = encode_screen_ok_toon(&reply);
        assert_eq!(
            toon_field(&toon, "ocr"),
            Some("HELLO"),
            "TOON screen.ok must include ocr: HELLO, got {toon}"
        );

        let extra = serde_json::json!({
            "width": reply.width,
            "height": reply.height,
            "rows": reply.rows.join("\n"),
            "ansi": reply.ansi,
            "png": reply.png.as_ref().map(|p| p.display().to_string()),
            "subagent": reply.subagent,
            "ocr": reply.ocr,
        });
        let json_text = crate::session_bus::render_reply(
            "screen",
            extra,
            &crate::session_bus::RenderOptions {
                format: crate::session_bus::OutputFormat::Json,
                verbosity: crate::session_bus::Verbosity::Normal,
                depth: 0,
            },
        );
        assert!(
            json_text.contains("HELLO"),
            "JSON screen reply must include OCR text, got {json_text}"
        );
        assert!(
            json_text.contains("ocr"),
            "JSON screen reply must include the ocr field, got {json_text}"
        );

        let mut reply_fields = std::collections::BTreeMap::new();
        reply_fields.insert("kind".into(), "screen.ok".into());
        reply_fields.insert("ok".into(), SCREEN_OK.into());
        reply_fields.insert("width".into(), "8".into());
        reply_fields.insert("height".into(), "2".into());
        reply_fields.insert("rows".into(), "HELLO".into());
        reply_fields.insert("ocr".into(), "HELLO".into());
        let from_toon = screen_reply_from_toon_fields(&reply_fields).expect("parse screen.ok");
        assert_eq!(from_toon.ocr.as_deref(), Some("HELLO"));

        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
#[path = "screen_png_lazy_tests.rs"]
mod screen_png_lazy_tests;
