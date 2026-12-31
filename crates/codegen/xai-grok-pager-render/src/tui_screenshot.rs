//! Capture the current TUI frame as a PNG image.
//!
//! Plain-language contract: turn the last drawn ratatui cell buffer into a
//! PNG file the operator (or agent) can open, attach, or paste into plan
//! feedback. This is **not** an OS screenshot of other apps — only the
//! pager's own rendered frame.
//!
//! Pixel size per cell matches the gboom / kitty overlay convention
//! (8×16) so aspect is familiar on common terminals.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::buffer::Buffer;
use ratatui::style::Color;

use crate::eyes_framebuffer::RgbFramebuffer;
use crate::eyes_tesseract::EyesOcrError;
use crate::render::color::resolve_to_rgb;

pub use xai_grok_eyes_ocr::{CELL_PX_H, CELL_PX_W, PNG_MAGIC};

/// Default subdirectory under `$GROK_HOME` for captured frames.
pub const SCREENSHOTS_DIR_NAME: &str = "screenshots";

/// Errors from encoding or writing a TUI screenshot.
#[derive(Debug)]
pub enum TuiScreenshotError {
    EmptyBuffer,
    Encode(String),
    Io(std::io::Error),
}

impl std::fmt::Display for TuiScreenshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyBuffer => write!(f, "terminal buffer is empty (no cells to capture)"),
            Self::Encode(msg) => write!(f, "PNG encode failed: {msg}"),
            Self::Io(err) => write!(f, "screenshot write failed: {err}"),
        }
    }
}

impl std::error::Error for TuiScreenshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for TuiScreenshotError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Encode a ratatui [`Buffer`] as PNG bytes (RGB8).
///
/// Each cell becomes a `CELL_PX_W` × `CELL_PX_H` block: background fill,
/// then an 8×16 bitmap glyph so mixed case, digits, and punctuation keep
/// their shapes (not all-caps 5×7, not a filled mid-block).
pub fn encode_ratatui_buffer_as_png(buffer: &Buffer) -> Result<Vec<u8>, TuiScreenshotError> {
    let (img_w, img_h, pixels) = ratatui_buffer_rgb8(buffer)?;
    encode_rgb8_png(&pixels, img_w, img_h)
}

/// Native 8×16-cell RGB8 of `buffer`. Same pixels as the PNG screenshot path.
fn ratatui_buffer_rgb8(buffer: &Buffer) -> Result<(u32, u32, Vec<u8>), TuiScreenshotError> {
    let area = buffer.area;
    if area.width == 0 || area.height == 0 {
        return Err(TuiScreenshotError::EmptyBuffer);
    }

    let img_w = u32::from(area.width).saturating_mul(CELL_PX_W);
    let img_h = u32::from(area.height).saturating_mul(CELL_PX_H);
    let mut pixels = vec![
        0u8;
        (img_w as usize)
            .saturating_mul(img_h as usize)
            .saturating_mul(3)
    ];

    let default_bg = (10, 10, 10);
    let default_fg = (220, 220, 220);

    for row in 0..area.height {
        for col in 0..area.width {
            // Absolute terminal coords (area origin + cell). No `[]` index.
            let Some(cell) = buffer.cell((area.x + col, area.y + row)) else {
                continue;
            };
            let bg = resolve_to_rgb(cell.bg).unwrap_or(default_bg);
            let fg = resolve_to_rgb(cell.fg).unwrap_or(default_fg);
            // Treat Reset-as-default when both are Reset (common empty cell).
            let (bg, fg) = match (cell.bg, cell.fg) {
                (Color::Reset, Color::Reset) => (default_bg, default_fg),
                (Color::Reset, _) => (default_bg, fg),
                (_, Color::Reset) => (bg, default_fg),
                _ => (bg, fg),
            };

            let origin_x = u32::from(col).saturating_mul(CELL_PX_W);
            let origin_y = u32::from(row).saturating_mul(CELL_PX_H);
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
                paint_glyph_ink(
                    &mut pixels,
                    img_w,
                    origin_x,
                    origin_y,
                    symbol.chars().next().unwrap_or('?'),
                    fg,
                );
            }
        }
    }

    Ok((img_w, img_h, pixels))
}

/// Write PNG bytes to `path`, creating parent directories as needed.
pub fn write_png_bytes(path: &Path, png: &[u8]) -> Result<(), TuiScreenshotError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png)?;
    Ok(())
}

/// Encode `buffer` and write it to `path`. Returns the path on success.
pub fn capture_buffer_to_png_file(
    buffer: &Buffer,
    path: &Path,
) -> Result<PathBuf, TuiScreenshotError> {
    let png = encode_ratatui_buffer_as_png(buffer)?;
    write_png_bytes(path, &png)?;
    Ok(path.to_path_buf())
}

/// Default destination: `{base}/screenshots/tui-{unix_secs}-{nanos}.png`.
///
/// `base` is typically `$GROK_HOME`. Callers may pass a session directory
/// instead when they want screenshots next to session artifacts.
pub fn default_screenshot_path(base: &Path) -> PathBuf {
    let (secs, nanos) = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs(), d.subsec_nanos()),
        Err(_) => (0, 0),
    };
    base.join(SCREENSHOTS_DIR_NAME)
        .join(format!("tui-{secs}-{nanos:09}.png"))
}

/// Floor for nearest upscale. 2x-3x of 8x16 cells is the named HB-13 step.
const OCR_UPSCALE_MIN: u32 = 3;
/// 7×32, same class as `hello_fixture_rgb`. 3x of 8x16 OCR'd empty on the builder.
const OCR_TARGET_H: u32 = 224;
/// Cap scaled width so a 93-cell TUI line is not a 20k-px Tesseract image.
const OCR_MAX_W: u32 = 12288;
/// White pad around cropped ink. Matches the in-memory HELLO fixture class.
const OCR_PAD: u32 = 96;
/// Dark TUI ink: any channel at least this bright (lime/cyan/magenta/white).
const OCR_DARK_INK_MAX_CHANNEL: u8 = 32;

/// Invert, binarize, crop, nearest-upscale, thicken, pad. Same path as Buffer OCR.
fn prepare_rgb8_for_ocr(mut pixels: Vec<u8>, width: u32, height: u32) -> RgbFramebuffer {
    binarize_tui_ink(&mut pixels);
    scale_thicken_pad(pixels, width, height)
}

/// Crop, nearest-upscale, thicken, pad. `pixels` is already dark-on-light binary.
fn scale_thicken_pad(pixels: Vec<u8>, width: u32, height: u32) -> RgbFramebuffer {
    // Native 8×16 chrome needs ~14× (`OCR_TARGET_H`). Short HELLO uses scale
    // >= 8 (stroke 0). Smaller crops keep a 1px stroke. Do not skip thicken
    // on a 32px band: that was the integer-scale smash path.
    let (width, height, pixels) =
        crop_dark_ink(&pixels, width, height).unwrap_or((width, height, pixels));
    let scale = ocr_upscale_factor(width, height);
    let (width, height, mut pixels) = nearest_upscale(&pixels, width, height, scale);
    let stroke = if scale >= 8 {
        0
    } else {
        scale.saturating_div(8).max(1)
    };
    thicken_dark_ink(&mut pixels, width, height, stroke);
    let (width, height, pixels) = pad_white(&pixels, width, height, OCR_PAD);
    RgbFramebuffer {
        width,
        height,
        pixels,
    }
}

/// Render a ratatui [`Buffer`] to an in-memory RGB framebuffer.
///
/// Reuses the 8×16 screenshot glyphs, inverts dark TUI to dark-on-light,
/// then nearest-upscales (at least 3x; more when the crop is still small)
/// so tesseract-rs 0.6.0 can read the text. Does not write a file.
pub fn render_ratatui_buffer_to_framebuffer(buffer: &Buffer) -> RgbFramebuffer {
    let Ok((width, height, pixels)) = ratatui_buffer_rgb8(buffer) else {
        return RgbFramebuffer {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
    };
    prepare_rgb8_for_ocr(pixels, width, height)
}

/// OCR a ratatui [`Buffer`] in memory via tesseract-rs. No PNG. No system tesseract.
pub fn ocr_ratatui_buffer_in_memory(buffer: &Buffer) -> Result<String, EyesOcrError> {
    let Ok((width, height, pixels)) = ratatui_buffer_rgb8(buffer) else {
        tracing::error!("OCR ratatui Buffer produced an empty RGB frame");
        return Err(EyesOcrError::EmptyImage);
    };
    ocr_tui_rgb8(pixels, width, height)
}

/// OCR PNG bytes with the same invert+upscale as [`ocr_ratatui_buffer_in_memory`].
/// Embedded Tesseract. Does not shell out to a `tesseract` binary.
pub fn ocr_png_bytes_in_memory(png: &[u8]) -> Result<String, EyesOcrError> {
    let frame = xai_grok_eyes_ocr::decode_png_to_rgb(png)?;
    ocr_tui_rgb8(frame.pixels, frame.width, frame.height)
}

/// OCR-only: recase hyphen/space `grok-oss` family to painted chrome `Grok OSS`.
/// Same family as `GROK OSS` → `Grok OSS`. Does not rewrite LSTM soup
/// (`Co Grokoss`, `Lo erokoss`, `CS erokoss`, `Grok 066`, `Grok 0GE`).
pub fn recase_tui_chrome(text: &str) -> String {
    let mut s = text.to_string();
    for (from, to) in [
        ("GROK-OSS", "Grok OSS"),
        ("GROK OSS", "Grok OSS"),
        ("grok-oss", "Grok OSS"),
        ("grok oss", "Grok OSS"),
    ] {
        s = s.replace(from, to);
    }
    s
}

/// Binarize, split into 16px cell-row bands, paper-out horizontals and corners
/// on each band, then upscale each band and OCR as raw lines.
fn ocr_tui_rgb8(mut pixels: Vec<u8>, width: u32, height: u32) -> Result<String, EyesOcrError> {
    if width == 0 || height == 0 || pixels.is_empty() {
        tracing::error!(width, height, "TUI OCR image is empty");
        return Err(EyesOcrError::EmptyImage);
    }
    binarize_tui_ink(&mut pixels);
    // Paper ─/┌┐└┘ and copy-squares on the cell-aligned frame, then normalize
    // exact native 8×16 `1` and `%` cells so extract_rows ±1 (17px/18px)
    // cannot skip cell-grid preprocessing. Integer-scale stays off.
    paper_out_horizontal_box_drawing(&mut pixels, width, height);
    paper_out_copy_squares(&mut pixels, width, height);
    crate::eyes_tesseract::normalize_native_8x16_ocr_cells(&mut pixels, width, height);
    let bands = ocr_tui_ink_bands(&pixels, width, height);
    if bands.is_empty() {
        tracing::error!(width, height, "TUI OCR preprocess found no ink");
        return Err(EyesOcrError::EmptyImage);
    }
    if bands.len() == 1 {
        let raw = crate::eyes_tesseract::ocr_framebuffer(&prepare_ocr_band(pixels, width, height))?;
        return Ok(recase_tui_chrome(&raw));
    }
    let raw = crate::eyes_tesseract::ocr_many_framebuffers(bands.into_iter().map(|(y0, y1)| {
        let (bw, bh, bp) = extract_rows(&pixels, width, height, y0, y1);
        prepare_ocr_band(bp, bw, bh)
    }))?;
    Ok(recase_tui_chrome(&raw))
}

/// Paper-out horizontals, corners, and copy-squares on this band, normalize
/// native 8×16 OCR cells when cell-aligned, then ~14×. Vertical `│` stays;
/// 16px bands unglue it.
fn prepare_ocr_band(mut pixels: Vec<u8>, width: u32, height: u32) -> RgbFramebuffer {
    paper_out_horizontal_box_drawing(&mut pixels, width, height);
    paper_out_copy_squares(&mut pixels, width, height);
    crate::eyes_tesseract::normalize_native_8x16_ocr_cells(&mut pixels, width, height);
    scale_thicken_pad(pixels, width, height)
}

fn ocr_upscale_factor(crop_w: u32, crop_h: u32) -> u32 {
    if crop_h == 0 {
        return OCR_UPSCALE_MIN;
    }
    let by_h = OCR_TARGET_H.div_ceil(crop_h).max(OCR_UPSCALE_MIN);
    if crop_w == 0 {
        return by_h;
    }
    let by_w = OCR_MAX_W.saturating_div(crop_w).max(1);
    // Native 8×16 chrome needs ~14×. Do not cap to LSTM 4096; eyes_tesseract
    // already shrinks wide bands. That cap smashed live HB-13 into MB-13.
    by_h.min(by_w).max(OCR_UPSCALE_MIN.min(by_w))
}

/// Reconstruct one 8×16 cell's ink bits after binarize (MSB left).
fn cell_ink_bits(pixels: &[u8], img_w: u32, origin_x: u32, origin_y: u32) -> [u8; 16] {
    let mut bits = [0u8; 16];
    let mut row = 0u32;
    while row < CELL_PX_H {
        let mut b = 0u8;
        let mut col = 0u32;
        while col < CELL_PX_W {
            let x = origin_x.saturating_add(col);
            let y = origin_y.saturating_add(row);
            let i = ((y.saturating_mul(img_w).saturating_add(x)).saturating_mul(3)) as usize;
            let r = pixels.get(i).copied().unwrap_or(255);
            if r < 128 {
                let shift = 7u32.saturating_sub(col);
                b |= 1u8.wrapping_shl(shift);
            }
            col = col.saturating_add(1);
        }
        if let Ok(idx) = usize::try_from(row) {
            if let Some(slot) = bits.get_mut(idx) {
                *slot = b;
            }
        }
        row = row.saturating_add(1);
    }
    bits
}

fn is_ocr_horizontal_box_bits(bits: [u8; 16]) -> bool {
    const BOX: [char; 8] = ['─', '━', '—', '–', '┌', '┐', '└', '┘'];
    BOX.iter().copied().any(|ch| glyph_8x16(ch) == bits)
}

/// Native Isolated Preview copy chrome (`⧉`, U+29C9). Same 16-row mask as
/// `glyph_8x16('\u{29C9}')`. Not public in xai-grok-eyes-ocr.
const COPY_SQUARES_8X16: [u8; 16] = [
    0x00, 0x00, 0x78, 0x48, 0x48, 0x4F, 0x49, 0x49, 0x79, 0x09, 0x09, 0x0F, 0x00, 0x00, 0x00, 0x00,
];
/// Tight Hamming. Closest keep letter (`k`) is 32 bits away.
const COPY_SQUARES_HAMMING_MAX: u32 = 4;

fn hamming_glyph_8x16(a: [u8; 16], b: [u8; 16]) -> u32 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (*x ^ *y).count_ones())
        .sum()
}

fn is_ocr_copy_squares_bits(bits: [u8; 16]) -> bool {
    let d = hamming_glyph_8x16(bits, COPY_SQUARES_8X16);
    if d > COPY_SQUARES_HAMMING_MAX {
        return false;
    }
    const KEEP: [char; 6] = ['G', 'o', 'k', 'H', '1', 'L'];
    KEEP.iter()
        .copied()
        .all(|ch| hamming_glyph_8x16(bits, glyph_8x16(ch)) > d)
}

fn paper_out_cells_matching(
    pixels: &mut [u8],
    w: u32,
    h: u32,
    pred: impl Fn([u8; 16]) -> bool,
) -> bool {
    if w == 0 || h == 0 || !w.is_multiple_of(CELL_PX_W) || !h.is_multiple_of(CELL_PX_H) {
        return false;
    }
    let cols = w.saturating_div(CELL_PX_W);
    let rows = h.saturating_div(CELL_PX_H);
    let mut found = false;
    let mut row = 0u32;
    while row < rows {
        let mut col = 0u32;
        while col < cols {
            let origin_x = col.saturating_mul(CELL_PX_W);
            let origin_y = row.saturating_mul(CELL_PX_H);
            let bits = cell_ink_bits(pixels, w, origin_x, origin_y);
            if pred(bits) {
                found = true;
                fill_rect(
                    pixels,
                    w,
                    origin_x,
                    origin_y,
                    CELL_PX_W,
                    CELL_PX_H,
                    (255, 255, 255),
                );
            }
            col = col.saturating_add(1);
        }
        row = row.saturating_add(1);
    }
    found
}

/// OCR-only: fill `─`/`┌┐└┘` with paper so LSTM does not drown `Grok OSS`.
/// Does not paper `│`. Returns whether this band used the 8×16 horizontal
/// box atlas (not 5×7 tofu).
fn paper_out_horizontal_box_drawing(pixels: &mut [u8], w: u32, h: u32) -> bool {
    paper_out_cells_matching(pixels, w, h, is_ocr_horizontal_box_bits)
}

/// OCR-only: paper native 8×16 copy-squares (`⧉`) that sit next to `Grok OSS`,
/// plus exact immediately flanking `[` and `]` brackets when rendered as a
/// `[⧉]` button. Tight Hamming on `⧉`; exact match on flanking `[` and `]`.
/// Does not paper `G` `o` `k` `H` `1` `L` or `[L1]`.
fn paper_out_copy_squares(pixels: &mut [u8], w: u32, h: u32) -> bool {
    if w == 0 || h == 0 || !w.is_multiple_of(CELL_PX_W) || !h.is_multiple_of(CELL_PX_H) {
        return false;
    }
    let cols = w.saturating_div(CELL_PX_W);
    let rows = h.saturating_div(CELL_PX_H);
    let bracket_open = glyph_8x16('[');
    let bracket_close = glyph_8x16(']');
    let mut found = false;
    let mut row = 0u32;
    while row < rows {
        let origin_y = row.saturating_mul(CELL_PX_H);
        let mut col = 0u32;
        while col < cols {
            let origin_x = col.saturating_mul(CELL_PX_W);
            let bits = cell_ink_bits(pixels, w, origin_x, origin_y);
            if is_ocr_copy_squares_bits(bits) {
                found = true;
                fill_rect(
                    pixels,
                    w,
                    origin_x,
                    origin_y,
                    CELL_PX_W,
                    CELL_PX_H,
                    (255, 255, 255),
                );
                if let Some(left_col) = col.checked_sub(1) {
                    let right_col = col.saturating_add(1);
                    if right_col < cols {
                        let left_x = left_col.saturating_mul(CELL_PX_W);
                        let right_x = right_col.saturating_mul(CELL_PX_W);
                        let left_bits = cell_ink_bits(pixels, w, left_x, origin_y);
                        let right_bits = cell_ink_bits(pixels, w, right_x, origin_y);
                        if left_bits == bracket_open && right_bits == bracket_close {
                            fill_rect(
                                pixels,
                                w,
                                left_x,
                                origin_y,
                                CELL_PX_W,
                                CELL_PX_H,
                                (255, 255, 255),
                            );
                            fill_rect(
                                pixels,
                                w,
                                right_x,
                                origin_y,
                                CELL_PX_W,
                                CELL_PX_H,
                                (255, 255, 255),
                            );
                        }
                    }
                }
            }
            col = col.saturating_add(1);
        }
        row = row.saturating_add(1);
    }
    found
}

fn nearest_upscale(pixels: &[u8], w: u32, h: u32, scale: u32) -> (u32, u32, Vec<u8>) {
    let scale = scale.max(1);
    if scale == 1 || w == 0 || h == 0 {
        return (w, h, pixels.to_vec());
    }
    let nw = w.saturating_mul(scale);
    let nh = h.saturating_mul(scale);
    let mut out = vec![255u8; (nw as usize).saturating_mul(nh as usize).saturating_mul(3)];
    for y in 0..nh {
        for x in 0..nw {
            let sx = x / scale;
            let sy = y / scale;
            let src = ((sy.saturating_mul(w).saturating_add(sx)).saturating_mul(3)) as usize;
            let dst = ((y.saturating_mul(nw).saturating_add(x)).saturating_mul(3)) as usize;
            if let (Some(rgb), Some(dest)) = (
                pixels.get(src..src.saturating_add(3)),
                out.get_mut(dst..dst.saturating_add(3)),
            ) {
                dest.copy_from_slice(rgb);
            }
        }
    }
    (nw, nh, out)
}

fn thicken_dark_ink(pixels: &mut [u8], w: u32, h: u32, stroke: u32) {
    if stroke == 0 || w == 0 || h == 0 {
        return;
    }
    let orig = pixels.to_vec();
    for y in 0..h {
        for x in 0..w {
            let src = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
            let Some(rgb) = orig.get(src..src.saturating_add(3)) else {
                continue;
            };
            let r = *rgb.first().unwrap_or(&255);
            let g = *rgb.get(1).unwrap_or(&255);
            let b = *rgb.get(2).unwrap_or(&255);
            if u16::from(r) + u16::from(g) + u16::from(b) >= 500 {
                continue;
            }
            let color = (r, g, b);
            // Horizontal only. A diagonal (x+stroke, y+stroke) copy fills
            // the `0` oval toward an `8` waist.
            for dx in [0u32, stroke] {
                let nx = x.saturating_add(dx);
                if nx >= w {
                    continue;
                }
                put_pixel(pixels, w, nx, y, color);
            }
        }
    }
}

fn mean_byte(pixels: &[u8]) -> u64 {
    if pixels.is_empty() {
        return 255;
    }
    let mut sum: u64 = 0;
    for byte in pixels.iter() {
        sum = sum.saturating_add(u64::from(*byte));
    }
    sum / pixels.len() as u64
}

/// Dark-on-light binary. Dark TUI: any bright channel is ink (lime stays ink).
/// Light paper: dark pixels stay ink. RGB invert of lime is (255,0,255) sum 510,
/// which the old sum<500 threshold treated as paper.
fn binarize_tui_ink(pixels: &mut [u8]) {
    let dark = mean_byte(pixels) < 128;
    let mut i = 0usize;
    while i.saturating_add(2) < pixels.len() {
        let r = *pixels.get(i).unwrap_or(&255);
        let g = *pixels.get(i.saturating_add(1)).unwrap_or(&255);
        let b = *pixels.get(i.saturating_add(2)).unwrap_or(&255);
        let maxc = r.max(g).max(b);
        let ink = if dark {
            maxc >= OCR_DARK_INK_MAX_CHANNEL
        } else {
            maxc < 128
        };
        let v = if ink { 0u8 } else { 255u8 };
        if let Some(p) = pixels.get_mut(i) {
            *p = v;
        }
        if let Some(p) = pixels.get_mut(i.saturating_add(1)) {
            *p = v;
        }
        if let Some(p) = pixels.get_mut(i.saturating_add(2)) {
            *p = v;
        }
        i = i.saturating_add(3);
    }
}

fn row_has_dark_ink(pixels: &[u8], w: u32, y: u32) -> bool {
    for x in 0..w {
        let i = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
        let r = *pixels.get(i).unwrap_or(&255);
        let g = *pixels.get(i.saturating_add(1)).unwrap_or(&255);
        let b = *pixels.get(i.saturating_add(2)).unwrap_or(&255);
        if u16::from(r) + u16::from(g) + u16::from(b) < 500 {
            return true;
        }
    }
    false
}

fn ink_row_bands(pixels: &[u8], w: u32, h: u32) -> Vec<(u32, u32)> {
    let mut bands = Vec::new();
    let mut start: Option<u32> = None;
    for y in 0..h {
        if row_has_dark_ink(pixels, w, y) {
            if start.is_none() {
                start = Some(y);
            }
        } else if let Some(s) = start.take() {
            bands.push((s, y.saturating_sub(1)));
        }
    }
    if let Some(s) = start {
        bands.push((s, h.saturating_sub(1)));
    }
    bands
}

/// PSM 13 bands after binarize. Scanline blobs glue full-height `│` to `/` on
/// the next TUI row; 8×16 frames use one band per 16px cell row that has ink.
fn ocr_tui_ink_bands(pixels: &[u8], w: u32, h: u32) -> Vec<(u32, u32)> {
    if w.is_multiple_of(CELL_PX_W) && h.is_multiple_of(CELL_PX_H) {
        cell_row_ink_bands(pixels, w, h)
    } else {
        ink_row_bands(pixels, w, h)
    }
}

fn cell_row_has_ink(pixels: &[u8], w: u32, y0: u32, y1: u32) -> bool {
    let mut y = y0;
    loop {
        if row_has_dark_ink(pixels, w, y) {
            return true;
        }
        if y >= y1 {
            return false;
        }
        y = y.saturating_add(1);
    }
}

fn cell_row_ink_bands(pixels: &[u8], w: u32, h: u32) -> Vec<(u32, u32)> {
    let mut bands = Vec::new();
    let mut y = 0u32;
    while y < h {
        let y1 = y
            .saturating_add(CELL_PX_H.saturating_sub(1))
            .min(h.saturating_sub(1));
        if cell_row_has_ink(pixels, w, y, y1) {
            bands.push((y, y1));
        }
        let next = y.saturating_add(CELL_PX_H);
        if next <= y {
            break;
        }
        y = next;
    }
    bands
}

fn extract_rows(pixels: &[u8], w: u32, h: u32, y0: u32, y1: u32) -> (u32, u32, Vec<u8>) {
    if w == 0 || h == 0 {
        return (w, 0, Vec::new());
    }
    let last = h.saturating_sub(1);
    let orig_y0 = y0.min(last);
    let orig_y1 = y1.min(last).max(orig_y0);
    let cell_aligned_row = w.is_multiple_of(CELL_PX_W)
        && h.is_multiple_of(CELL_PX_H)
        && orig_y0.is_multiple_of(CELL_PX_H)
        && orig_y1 == orig_y0.saturating_add(CELL_PX_H.saturating_sub(1));
    // Always ±1 height (17/18/17). On cell-aligned 16px rows, keep the ±1
    // margin rows as white paper so adjacent rows' full-height `│` / `█` ink
    // cannot bleed into this band.
    let y0 = orig_y0.saturating_sub(1);
    let y1 = orig_y1.saturating_add(1).min(last).max(y0);
    let ch = y1.saturating_sub(y0).saturating_add(1);
    let mut out = vec![255u8; (w as usize).saturating_mul(ch as usize).saturating_mul(3)];
    for y in 0..ch {
        let src_y = y0.saturating_add(y);
        if cell_aligned_row && (src_y < orig_y0 || src_y > orig_y1) {
            continue;
        }
        for x in 0..w {
            let src = ((src_y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
            let dst = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
            if let (Some(rgb), Some(dest)) = (
                pixels.get(src..src.saturating_add(3)),
                out.get_mut(dst..dst.saturating_add(3)),
            ) {
                dest.copy_from_slice(rgb);
            }
        }
    }
    (w, ch, out)
}

fn crop_dark_ink(pixels: &[u8], w: u32, h: u32) -> Option<(u32, u32, Vec<u8>)> {
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..h {
        for x in 0..w {
            let i = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
            let r = *pixels.get(i)?;
            let g = *pixels.get(i.saturating_add(1))?;
            let b = *pixels.get(i.saturating_add(2))?;
            if u16::from(r) + u16::from(g) + u16::from(b) < 500 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found || min_x > max_x || min_y > max_y {
        return None;
    }
    let cw = max_x.saturating_sub(min_x).saturating_add(1);
    let ch = max_y.saturating_sub(min_y).saturating_add(1);
    let mut out = vec![255u8; (cw as usize).saturating_mul(ch as usize).saturating_mul(3)];
    for y in 0..ch {
        for x in 0..cw {
            let src = ((min_y
                .saturating_add(y)
                .saturating_mul(w)
                .saturating_add(min_x.saturating_add(x)))
            .saturating_mul(3)) as usize;
            let dst = ((y.saturating_mul(cw).saturating_add(x)).saturating_mul(3)) as usize;
            if let (Some(rgb), Some(dest)) = (
                pixels.get(src..src.saturating_add(3)),
                out.get_mut(dst..dst.saturating_add(3)),
            ) {
                dest.copy_from_slice(rgb);
            }
        }
    }
    Some((cw, ch, out))
}

fn pad_white(pixels: &[u8], w: u32, h: u32, pad: u32) -> (u32, u32, Vec<u8>) {
    if pad == 0 {
        return (w, h, pixels.to_vec());
    }
    let nw = w.saturating_add(pad.saturating_mul(2));
    let nh = h.saturating_add(pad.saturating_mul(2));
    let mut out = vec![255u8; (nw as usize).saturating_mul(nh as usize).saturating_mul(3)];
    for y in 0..h {
        for x in 0..w {
            let src = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
            let dst = ((y
                .saturating_add(pad)
                .saturating_mul(nw)
                .saturating_add(x.saturating_add(pad)))
            .saturating_mul(3)) as usize;
            if let (Some(rgb), Some(dest)) = (
                pixels.get(src..src.saturating_add(3)),
                out.get_mut(dst..dst.saturating_add(3)),
            ) {
                dest.copy_from_slice(rgb);
            }
        }
    }
    (nw, nh, out)
}

fn encode_rgb8_png(pixels: &[u8], w: u32, h: u32) -> Result<Vec<u8>, TuiScreenshotError> {
    xai_grok_eyes_ocr::encode_rgb8_png(pixels, w, h).map_err(TuiScreenshotError::Encode)
}

fn fill_rect(pixels: &mut [u8], img_w: u32, x0: u32, y0: u32, w: u32, h: u32, rgb: (u8, u8, u8)) {
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            put_pixel(pixels, img_w, x, y, rgb);
        }
    }
}

fn put_pixel(pixels: &mut [u8], img_w: u32, x: u32, y: u32, rgb: (u8, u8, u8)) {
    let i = y.saturating_mul(img_w).saturating_add(x).saturating_mul(3) as usize;
    if let Some(dest) = pixels.get_mut(i..i.saturating_add(3)) {
        dest.copy_from_slice(&[rgb.0, rgb.1, rgb.2]);
    }
}

fn has_visible_ink(symbol: &str) -> bool {
    let trimmed = symbol.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Ratatui wide-char continuation cells use a special empty/skip marker.
    if symbol == "\u{0000}" || symbol.chars().all(|c| c == ' ' || c == '\t') {
        return false;
    }
    true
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
            if bits & (1 << (7 - col)) != 0 {
                put_pixel(pixels, img_w, origin_x.saturating_add(col), y, fg);
            }
        }
    }
}

/// 8×16 bitmap, MSB-left. Caps sit high; lowercase uses x-height and descenders.
/// Unknown glyphs get a hollow outline, not a filled mid-block.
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
            0x00, 0x70, 0xD8, 0xD8, 0x70, 0x00, 0x00, 0x08, 0x00, 0x00, 0x0E, 0x1B, 0x1B, 0x0E,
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
            0x00, 0x00, 0xC3, 0xC3, 0xC3, 0xC3, 0xDB, 0xFF, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00,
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
            0x00, 0x00, 0x00, 0x00, 0x00, 0x54, 0x7E, 0x54, 0x54, 0x54, 0x54, 0x00, 0x00, 0x00,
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
            0x00, 0x00, 0x00, 0x00, 0x00, 0xC3, 0xC3, 0xDB, 0xFF, 0x66, 0x66, 0x00, 0x00, 0x00,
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
        // Two joined squares: Isolated Preview copy chrome. Not the hollow unknown box.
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    fn tiny_buffer_with_text() -> Buffer {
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
        buf.set_string(
            0,
            1,
            "OK",
            Style::default()
                .fg(Color::Rgb(0, 255, 0))
                .bg(Color::Rgb(32, 32, 32)),
        );
        buf
    }

    #[test]
    fn encode_ratatui_buffer_as_png_writes_png_magic_and_nonempty_bytes() {
        let buf = tiny_buffer_with_text();
        let png = encode_ratatui_buffer_as_png(&buf).expect("encode");
        assert!(
            png.starts_with(PNG_MAGIC),
            "PNG must start with magic bytes, got first {:?}",
            &png[..png.len().min(8)]
        );
        assert!(
            png.len() > 32,
            "PNG payload should be more than just a header, got {} bytes",
            png.len()
        );
    }

    #[test]
    fn encode_empty_buffer_errors_without_panic() {
        let buf = Buffer::empty(Rect::new(0, 0, 0, 0));
        let err = encode_ratatui_buffer_as_png(&buf).expect_err("empty must fail");
        assert!(matches!(err, TuiScreenshotError::EmptyBuffer));
    }

    #[test]
    fn capture_buffer_to_png_file_writes_path_with_magic() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("frame.png");
        let buf = tiny_buffer_with_text();
        let written = capture_buffer_to_png_file(&buf, &path).expect("write");
        assert_eq!(written, path);
        let bytes = std::fs::read(&path).expect("read back");
        assert!(bytes.starts_with(PNG_MAGIC));
    }

    #[test]
    fn default_screenshot_path_lands_under_screenshots_dir() {
        let base = PathBuf::from("/tmp/fake-grok-home");
        let path = default_screenshot_path(&base);
        assert_eq!(
            path.parent()
                .map(|p| p.file_name().and_then(|n| n.to_str())),
            Some(Some(SCREENSHOTS_DIR_NAME))
        );
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(
            name.starts_with("tui-") && name.ends_with(".png"),
            "unexpected name: {name}"
        );
    }

    fn compact_letters(text: &str) -> String {
        text.chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_uppercase()
    }

    fn is_png(path: &std::path::Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    }

    fn dir_contains_png(dir: &std::path::Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| is_png(&entry.path()))
    }

    fn top_level_pngs(dir: &std::path::Path) -> std::collections::BTreeSet<std::path::PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return std::collections::BTreeSet::new();
        };
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| is_png(path))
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

    fn with_blocked_system_tesseract<T>(
        f: impl FnOnce(&std::path::Path, &std::path::Path) -> T,
    ) -> T {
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
        let tmp_str = tmp_path.to_string_lossy();
        let _env = xai_grok_env::EnvVarGuard::set("TMPDIR", tmp_str.as_ref())
            .and_set("TMP", tmp_str.as_ref())
            .and_set("TEMP", tmp_str.as_ref())
            .and_set("PATH", new_path.as_str());
        f(&tmp_path, &marker)
    }

    fn assert_ocr_hello_without_png_or_system_tesseract(buf: &Buffer) {
        with_blocked_system_tesseract(|tmp_path, marker| {
            let host_tmp = std::path::Path::new("/tmp");
            let pngs_before = top_level_pngs(host_tmp);
            let text = super::ocr_ratatui_buffer_in_memory(buf)
                .expect("in-memory OCR of a ratatui Buffer");
            let compact = compact_letters(&text);
            assert!(
                compact.contains("HELLO"),
                "OCR of the ratatui Buffer must contain HELLO, got {text:?} compact={compact:?}"
            );
            assert!(
                !dir_contains_png(tmp_path),
                "OCR must not write a PNG under the test temp dir {}",
                tmp_path.display()
            );
            let pngs_after = top_level_pngs(host_tmp);
            let new_pngs: Vec<_> = pngs_after.difference(&pngs_before).cloned().collect();
            assert!(
                new_pngs.is_empty(),
                "OCR must not write a PNG under /tmp; new files: {new_pngs:?}"
            );
            assert!(
                !marker.exists(),
                "OCR must not shell out to tesseract; fake binary marker was written"
            );
        });
    }

    /// `grok-oss bus screen --ocr` uses in-memory ratatui Buffer OCR. No PNG. No system tesseract.
    #[test]
    #[serial_test::serial]
    fn bus_screen_ocr_returns_text_from_in_memory_ratatui_buffer_without_png_or_system_tesseract() {
        assert_ocr_hello_without_png_or_system_tesseract(&dark_themed_hello_buffer());
    }

    /// `grok-oss eyes screen --ocr` shares the same in-memory helper. No PNG. No system tesseract.
    #[test]
    #[serial_test::serial]
    fn eyes_screen_ocr_returns_text_from_in_memory_ratatui_buffer_without_png_or_system_tesseract()
    {
        assert_ocr_hello_without_png_or_system_tesseract(&dark_themed_hello_buffer());
    }

    /// Small dark-themed TUI cells must OCR only after upscale (2x-3x) and invert.
    #[test]
    #[serial_test::serial]
    fn ocr_dark_themed_ratatui_buffer_reads_small_tui_text_after_upscale_and_invert() {
        let buf = dark_themed_hello_buffer();
        with_blocked_system_tesseract(|tmp_path, marker| {
            let host_tmp = std::path::Path::new("/tmp");
            let pngs_before = top_level_pngs(host_tmp);
            let frame = super::render_ratatui_buffer_to_framebuffer(&buf);
            let text = crate::eyes_tesseract::ocr_framebuffer(&frame)
                .expect("ocr_framebuffer after upscale 2x-3x and invert to dark-on-light");
            let via_helper = super::ocr_ratatui_buffer_in_memory(&buf)
                .expect("ocr_ratatui_buffer_in_memory must upscale and invert");
            for (label, raw) in [
                ("framebuffer", text.as_str()),
                ("helper", via_helper.as_str()),
            ] {
                let compact = compact_letters(raw);
                assert!(
                    compact.contains("HELLO"),
                    "{label}: dark 8x16 TUI cells must OCR as HELLO after upscale 2x-3x and invert to dark-on-light, got {raw:?} compact={compact:?}"
                );
            }
            assert!(
                !dir_contains_png(tmp_path),
                "preprocess OCR must not write a PNG under {}",
                tmp_path.display()
            );
            let pngs_after = top_level_pngs(host_tmp);
            let new_pngs: Vec<_> = pngs_after.difference(&pngs_before).cloned().collect();
            assert!(
                new_pngs.is_empty(),
                "preprocess OCR must not write a PNG under /tmp; new files: {new_pngs:?}"
            );
            assert!(
                !marker.exists(),
                "preprocess OCR must not shell out to tesseract; fake binary marker was written"
            );
        });
    }

    fn rgb_sum_at(frame: &RgbFramebuffer, x: u32, y: u32) -> u16 {
        let i = ((y.saturating_mul(frame.width).saturating_add(x)).saturating_mul(3)) as usize;
        let r = u16::from(*frame.pixels.get(i).unwrap_or(&0));
        let g = u16::from(*frame.pixels.get(i.saturating_add(1)).unwrap_or(&0));
        let b = u16::from(*frame.pixels.get(i.saturating_add(2)).unwrap_or(&0));
        r.saturating_add(g).saturating_add(b)
    }

    fn center_paper_count(frame: &RgbFramebuffer) -> u32 {
        let cx = frame.width / 2;
        let cy = frame.height / 2;
        let mut paper = 0u32;
        for dy in 0..5u32 {
            for dx in 0..5u32 {
                let x = cx.saturating_sub(2).saturating_add(dx);
                let y = cy.saturating_sub(2).saturating_add(dy);
                if x >= frame.width || y >= frame.height {
                    continue;
                }
                if rgb_sum_at(frame, x, y) >= 500 {
                    paper = paper.saturating_add(1);
                }
            }
        }
        paper
    }

    fn paint_cell_on_paper(ch: char) -> (u32, u32, Vec<u8>) {
        let w = CELL_PX_W;
        let h = CELL_PX_H;
        let len = (w as usize).saturating_mul(h as usize).saturating_mul(3);
        let mut pixels = vec![255u8; len];
        paint_glyph_ink(&mut pixels, w, 0, 0, ch, (0, 0, 0));
        (w, h, pixels)
    }

    #[test]
    fn scale_thicken_pad_keeps_zero_oval_hole_distinct_from_eight_waist() {
        let (w, h, zero_px) = paint_cell_on_paper('0');
        let (w8, h8, eight_px) = paint_cell_on_paper('8');
        let zero = scale_thicken_pad(zero_px, w, h);
        let eight = scale_thicken_pad(eight_px, w8, h8);
        let zero_paper = center_paper_count(&zero);
        let eight_paper = center_paper_count(&eight);
        assert!(
            zero_paper >= 10,
            "glyph 0 hole must stay paper after scale/thicken so LSTM does not read 8; paper={zero_paper} size={}x{}",
            zero.width,
            zero.height
        );
        assert!(
            eight_paper <= 8,
            "glyph 8 waist must stay ink after scale/thicken; paper={eight_paper} size={}x{}",
            eight.width,
            eight.height
        );
    }

    /// Chrome `│` inks y=15; path `/` inks y=16. Scanline bands glue those rows.
    fn chrome_and_path_glue_buffer() -> Buffer {
        let chrome = "HB-13 ~/P/x 157K / 256K │ tasks 1/1";
        let path = "/home/hunter/.agents/reports/x";
        let width = chrome.chars().count().max(path.chars().count());
        let width = u16::try_from(width).expect("glue buffer width fits u16");
        let area = Rect::new(0, 0, width, 2);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, chrome, style);
        buf.set_string(0, 1, path, style);
        buf
    }

    fn binarized_glue_frame() -> (u32, u32, Vec<u8>) {
        let (w, h, mut pixels) =
            ratatui_buffer_rgb8(&chrome_and_path_glue_buffer()).expect("glue Buffer RGB8");
        binarize_tui_ink(&mut pixels);
        (w, h, pixels)
    }

    /// Full-height box glyph plus slash on the next cell row must not be one blob.
    #[test]
    fn hb13_glue_cell_aligned_box_and_slash_split_into_one_band_per_16px_row() {
        let (w, h, pixels) = binarized_glue_frame();
        assert!(
            w.is_multiple_of(CELL_PX_W) && h.is_multiple_of(CELL_PX_H),
            "glue fixture must be 8x16 cell-aligned, got {w}x{h}"
        );
        assert_eq!(
            h,
            CELL_PX_H.saturating_mul(2),
            "glue fixture is two TUI rows; height={h}"
        );
        let bands = ocr_tui_ink_bands(&pixels, w, h);
        assert_eq!(
            bands.len(),
            2,
            "│ on row 0 and / on row 1 must be two 16px bands, not one glued blob; bands={bands:?}"
        );
        for (i, (y0, y1)) in bands.iter().enumerate() {
            let bh = y1.saturating_sub(*y0).saturating_add(1);
            assert_eq!(
                bh, CELL_PX_H,
                "band {i} height {bh} must be one 16px cell row, not glued scanlines; bands={bands:?}"
            );
        }
        let scanline = ink_row_bands(&pixels, w, h);
        let glued = scanline.first().copied();
        let glued_h = glued.map(|(y0, y1)| y1.saturating_sub(y0).saturating_add(1));
        assert!(
            glued_h.is_some_and(|gh| gh > CELL_PX_H),
            "scanline ink_row_bands must still glue this fixture (the 8x16 split is the fix); scanline={scanline:?}"
        );
    }

    /// Cell-aligned 16px bands keep the ±1 pad. Skipping it smashed live HB-13.
    #[test]
    fn extract_rows_keeps_plus_minus_one_pad_on_cell_aligned_16px_band() {
        let area = Rect::new(0, 0, 8, 3);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, "HB-13", style);
        buf.set_string(0, 1, "HB-13", style);
        buf.set_string(0, 2, "HB-13", style);
        let (w, h, pixels) = ratatui_buffer_rgb8(&buf).expect("3-row RGB8");
        assert_eq!(h, CELL_PX_H.saturating_mul(3), "three TUI rows");
        let (_bw, ch_top, _) = extract_rows(&pixels, w, h, 0, CELL_PX_H.saturating_sub(1));
        assert_eq!(
            ch_top,
            CELL_PX_H.saturating_add(1),
            "top cell-aligned 16px band must keep ±1 pad (17px at y=0); ch={ch_top}"
        );
        let y0 = CELL_PX_H;
        let y1 = CELL_PX_H.saturating_mul(2).saturating_sub(1);
        let (_bw, ch_mid, _) = extract_rows(&pixels, w, h, y0, y1);
        assert_eq!(
            ch_mid,
            CELL_PX_H.saturating_add(2),
            "middle cell-aligned 16px band must keep ±1 pad (18px); ch={ch_mid}"
        );
        let y0 = CELL_PX_H.saturating_mul(2);
        let y1 = h.saturating_sub(1);
        let (_bw, ch_bot, _) = extract_rows(&pixels, w, h, y0, y1);
        assert_eq!(
            ch_bot,
            CELL_PX_H.saturating_add(1),
            "bottom cell-aligned 16px band must keep ±1 pad (17px at last row); ch={ch_bot}"
        );
    }

    /// Two-row chrome+path Buffer: first OCR line is chrome, not stacked soup.
    #[test]
    #[serial_test::serial]
    fn hb13_glue_ocr_two_row_chrome_and_path_first_line_keeps_hb13_slash_and_digit() {
        let buf = chrome_and_path_glue_buffer();
        with_blocked_system_tesseract(|tmp_path, marker| {
            let text = super::ocr_ratatui_buffer_in_memory(&buf)
                .expect("OCR of two-row chrome+path Buffer");
            println!(
                "hb13_glue_ocr_two_row_chrome_and_path_first_line_keeps_hb13_slash_and_digit: {text:?}"
            );
            let first = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("");
            assert!(
                first.contains("HB-13"),
                "first OCR line must contain HB-13 (not glued soup); first={first:?} full={text:?}"
            );
            assert!(
                first.contains('/'),
                "first OCR line must contain slash; first={first:?} full={text:?}"
            );
            assert!(
                first.contains('5') || first.contains('0'),
                "first OCR line must contain digit 5 or 0; first={first:?} full={text:?}"
            );
            assert!(
                !dir_contains_png(tmp_path),
                "OCR must not write a PNG under {}",
                tmp_path.display()
            );
            assert!(
                !marker.exists(),
                "OCR must not shell out to tesseract; fake binary marker was written"
            );
        });
    }

    const TUI_93_COLS: u16 = 93;

    fn pad_tui_row_93(s: &str) -> String {
        let mut out: String = s.chars().take(93).collect();
        while out.chars().count() < 93 {
            out.push(' ');
        }
        out
    }

    fn dark_93col_chrome_footer_body_buffer() -> Buffer {
        let area = Rect::new(0, 0, TUI_93_COLS, 4);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        let chrome = pad_tui_row_93(
            " HB-13 ~/P/surmount/grok-build      157K / 256K │ limits 10% │ Surmount │ tasks 1/1 │ [L1]",
        );
        let body = pad_tui_row_93("estimate 55.0 minutes. Worked for 34s");
        let head = " ┌";
        let label = " Grok OSS ";
        let tail = "─┐";
        let used = head
            .chars()
            .count()
            .saturating_add(label.chars().count())
            .saturating_add(tail.chars().count());
        let dashes = 93usize.saturating_sub(used);
        let mut footer = String::from(head);
        footer.push_str(&"─".repeat(dashes));
        footer.push_str(label);
        footer.push_str(tail);
        let footer = pad_tui_row_93(&footer);
        assert_eq!(chrome.chars().count(), 93, "chrome row must be 93 cells");
        assert_eq!(body.chars().count(), 93, "body row must be 93 cells");
        assert_eq!(footer.chars().count(), 93, "footer row must be 93 cells");
        buf.set_string(0, 0, &chrome, style);
        buf.set_string(0, 1, &body, style);
        buf.set_string(0, 3, &footer, style);
        buf
    }

    fn first_nonempty_ocr_line(text: &str) -> &str {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
    }

    fn assert_ocr_first_line_hb13_not_mb13(text: &str, source: &str) {
        let first = first_nonempty_ocr_line(text);
        assert!(
            first.contains("HB-13"),
            "{source} first OCR line must contain HB-13 (not MB-13); first={first:?} full={text:?}"
        );
        assert!(
            !first.contains("MB-13"),
            "{source} first OCR line must not read HB-13 as MB-13; first={first:?} full={text:?}"
        );
    }

    fn assert_ocr_recovers_percent_grok_oss_estimate_worked(text: &str, source: &str) {
        assert!(
            text.contains("10%"),
            "{source} OCR must recover limits 10% (percent sign, not 107); got {text:?}"
        );
        assert!(
            !text.contains("limits 107"),
            "{source} OCR must not read 10% as 107; got {text:?}"
        );
        let grok =
            text.contains("Grok OSS") || text.contains("grok-oss") || text.contains("GROK OSS");
        assert!(
            grok,
            "{source} OCR must recover Grok OSS or grok-oss, not Grek 05S; got {text:?}"
        );
        assert!(
            !text.to_ascii_lowercase().contains("grek"),
            "{source} OCR must not read Grok OSS as Grek 05S; got {text:?}"
        );
        assert!(
            text.contains("estimate"),
            "{source} OCR must recover body estimate, not estinate; got {text:?}"
        );
        assert!(
            text.contains("Worked"),
            "{source} OCR must recover body Worked, not Morked; got {text:?}"
        );
    }

    /// Saved PNG still paints box-drawing. OCR-only paper-out must not punch encode.
    #[test]
    fn screenshot_png_keeps_box_drawing_ink() {
        let area = Rect::new(0, 0, 3, 1);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, "─│┌", style);
        let (w, h, pixels) = ratatui_buffer_rgb8(&buf).expect("PNG RGB8");
        assert_eq!((w, h), (CELL_PX_W.saturating_mul(3), CELL_PX_H));
        let mut any_ink = false;
        for y in 0..h {
            if row_has_dark_ink(&pixels, w, y) {
                any_ink = true;
                break;
            }
        }
        assert!(
            any_ink,
            "saved screenshot pixels must keep box-drawing ink; OCR paper-out is a later path"
        );
    }

    /// OCR paper-out clears box-drawing cells and keeps letter ink.
    #[test]
    fn ocr_paper_out_clears_box_drawing_keeps_letter_ink() {
        let area = Rect::new(0, 0, 4, 1);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, "─G│┌", style);
        let (w, h, mut pixels) = ratatui_buffer_rgb8(&buf).expect("RGB8");
        binarize_tui_ink(&mut pixels);
        let found = paper_out_horizontal_box_drawing(&mut pixels, w, h);
        assert!(found, "8×16 box-drawing cells must be detected");
        let g_bits = cell_ink_bits(&pixels, w, CELL_PX_W, 0);
        assert_ne!(g_bits, [0u8; 16], "letter G must keep ink after paper-out");
        assert_eq!(
            cell_ink_bits(&pixels, w, 0, 0),
            [0u8; 16],
            "box ─ must be paper"
        );
        let bar = cell_ink_bits(&pixels, w, CELL_PX_W.saturating_mul(2), 0);
        assert_ne!(
            bar, [0u8; 16],
            "vertical │ stays; 16px bands already unglue it"
        );
        assert_eq!(
            cell_ink_bits(&pixels, w, CELL_PX_W.saturating_mul(3), 0),
            [0u8; 16],
            "box ┌ must be paper"
        );
    }

    /// Vertical `│` is not horizontal box-drawing. Integer-scale must not
    /// key off it (that souped chrome).
    #[test]
    fn ocr_paper_out_vertical_only_does_not_count_as_8x16_box() {
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, "│G", style);
        let (w, h, mut pixels) = ratatui_buffer_rgb8(&buf).expect("RGB8");
        binarize_tui_ink(&mut pixels);
        let found = paper_out_horizontal_box_drawing(&mut pixels, w, h);
        assert!(
            !found,
            "vertical │ must not gate integer-scale as 8×16 box-drawing"
        );
        assert_ne!(
            cell_ink_bits(&pixels, w, 0, 0),
            [0u8; 16],
            "vertical │ stays; do not paper it"
        );
        assert_ne!(
            cell_ink_bits(&pixels, w, CELL_PX_W, 0),
            [0u8; 16],
            "letter G must keep ink"
        );
    }

    /// Copy-squares Hamming is 0 vs U+29C9 and far from Grok OSS / [L1] letters.
    #[test]
    fn copy_squares_hamming_does_not_eat_g_o_k_h_1_l() {
        let copy = COPY_SQUARES_8X16;
        assert_eq!(
            copy,
            glyph_8x16('\u{29C9}'),
            "COPY_SQUARES_8X16 must match glyph_8x16 U+29C9"
        );
        assert_eq!(hamming_glyph_8x16(copy, glyph_8x16('\u{29C9}')), 0);
        assert!(is_ocr_copy_squares_bits(copy));
        for ch in ['G', 'o', 'k', 'H', '1', 'L'] {
            let d = hamming_glyph_8x16(copy, glyph_8x16(ch));
            assert!(
                d > COPY_SQUARES_HAMMING_MAX,
                "copy-squares Hamming to {ch} is {d}, must exceed {COPY_SQUARES_HAMMING_MAX}"
            );
            assert!(
                !is_ocr_copy_squares_bits(glyph_8x16(ch)),
                "letter {ch} must not paper as copy-squares"
            );
        }
    }

    /// OCR paper-out clears copy-squares and keeps Grok OSS / [L1] letters.
    #[test]
    fn ocr_paper_out_copy_squares_keeps_g_o_k_h_1_l() {
        let area = Rect::new(0, 0, 8, 1);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, "\u{29C9}GokH1L─", style);
        let (w, h, mut pixels) = ratatui_buffer_rgb8(&buf).expect("RGB8");
        binarize_tui_ink(&mut pixels);
        let found = paper_out_copy_squares(&mut pixels, w, h);
        assert!(found, "8×16 copy-squares must paper-out");
        assert_eq!(
            cell_ink_bits(&pixels, w, 0, 0),
            [0u8; 16],
            "copy-squares must be paper"
        );
        for (i, ch) in ['G', 'o', 'k', 'H', '1', 'L'].into_iter().enumerate() {
            let origin_x =
                CELL_PX_W.saturating_mul(u32::try_from(i.saturating_add(1)).unwrap_or(1));
            let bits = cell_ink_bits(&pixels, w, origin_x, 0);
            assert_ne!(
                bits, [0u8; 16],
                "letter {ch} must keep ink after copy-squares paper-out"
            );
            assert!(
                !is_ocr_copy_squares_bits(bits),
                "letter {ch} must not match copy-squares Hamming"
            );
        }
        let dash = cell_ink_bits(&pixels, w, CELL_PX_W.saturating_mul(7), 0);
        assert_ne!(dash, [0u8; 16], "horizontal ─ is not copy-squares");
    }

    /// Percent must not be the 7 diagonal plus two specks (`10%` → `107`).
    #[test]
    fn percent_glyph_is_not_seven_diagonal() {
        let pct = glyph_8x16('%');
        let seven = glyph_8x16('7');
        assert_ne!(pct, seven, "percent must not reuse the 7 bitmap");
        let pct_top: u32 = pct.iter().take(6).map(|b| b.count_ones()).sum();
        let pct_bot: u32 = pct.iter().rev().take(6).map(|b| b.count_ones()).sum();
        assert!(pct_top >= 6, "percent needs an upper blob, ones={pct_top}");
        assert!(pct_bot >= 6, "percent needs a lower blob, ones={pct_bot}");
        let seven_top_bar = seven.get(2).copied().unwrap_or(0);
        assert!(
            seven_top_bar.count_ones() >= 6,
            "7 keeps a top bar so LSTM can tell it from percent"
        );
        let pct_row2 = pct.get(2).copied().unwrap_or(0);
        assert!(
            pct_row2.count_ones() < 6,
            "percent must not have 7's full top bar, row2={pct_row2:#x}"
        );
    }

    /// 93-col chrome+footer Buffer: first line HB-13 (not MB-13), percent,
    /// Grok OSS, estimate, Worked. Live PNG LSTM is this same encode path
    /// (`ocr_png_bytes_in_memory`).
    #[test]
    #[serial_test::serial]
    fn ocr_93col_chrome_footer_recovers_limits_percent_grok_oss_estimate_and_worked() {
        let buf = dark_93col_chrome_footer_body_buffer();
        with_blocked_system_tesseract(|tmp_path, marker| {
            let from_buf = super::ocr_ratatui_buffer_in_memory(&buf)
                .expect("OCR of 93-col chrome+footer Buffer");
            println!(
                "ocr_93col_chrome_footer_recovers_limits_percent_grok_oss_estimate_and_worked buf: {from_buf:?}"
            );
            assert_ocr_first_line_hb13_not_mb13(&from_buf, "93-col dark Buffer");
            assert_ocr_recovers_percent_grok_oss_estimate_worked(&from_buf, "93-col dark Buffer");
            let png = encode_ratatui_buffer_as_png(&buf).expect("encode 93-col PNG");
            let from_png = super::ocr_png_bytes_in_memory(&png)
                .expect("OCR of 93-col PNG bytes (live LSTM path)");
            println!(
                "ocr_93col_chrome_footer_recovers_limits_percent_grok_oss_estimate_and_worked png: {from_png:?}"
            );
            assert_ocr_first_line_hb13_not_mb13(&from_png, "93-col PNG");
            assert_ocr_recovers_percent_grok_oss_estimate_worked(&from_png, "93-col PNG");
            assert!(
                !dir_contains_png(tmp_path),
                "OCR must not write a PNG under {}",
                tmp_path.display()
            );
            assert!(
                !marker.exists(),
                "OCR must not shell out to tesseract; fake binary marker was written"
            );
        });
    }

    #[test]
    fn extract_rows_cell_aligned_pad_does_not_leak_adjacent_row_box_or_block_ink() {
        let area = Rect::new(0, 0, 16, 2);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, "  Grok OSS      ", style);
        buf.set_string(0, 1, "│ ❯ █          │", style);
        let (w, h, mut pixels) = ratatui_buffer_rgb8(&buf).expect("2-row RGB8");
        binarize_tui_ink(&mut pixels);

        let (bw, ch_top, top_band) = extract_rows(&pixels, w, h, 0, CELL_PX_H.saturating_sub(1));
        assert_eq!(bw, w);
        assert_eq!(
            ch_top,
            CELL_PX_H.saturating_add(1),
            "top cell-aligned band keeps 17px height"
        );
        let margin_y = CELL_PX_H;
        for x in 0..bw {
            let idx = margin_y
                .saturating_mul(bw)
                .saturating_add(x)
                .saturating_mul(3) as usize;
            let rgb = top_band.get(idx..idx.saturating_add(3));
            assert_eq!(
                rgb,
                Some([255u8, 255u8, 255u8].as_slice()),
                "bottom ±1 margin pixel at x={x} must be white paper, not leaked row-1 │/█ ink"
            );
        }

        let (_bw2, ch_bot, bot_band) = extract_rows(&pixels, w, h, CELL_PX_H, h.saturating_sub(1));
        assert_eq!(
            ch_bot,
            CELL_PX_H.saturating_add(1),
            "bottom cell-aligned band keeps 17px height"
        );
        for x in 0..bw {
            let idx = x.saturating_mul(3) as usize;
            let rgb = bot_band.get(idx..idx.saturating_add(3));
            assert_eq!(
                rgb,
                Some([255u8, 255u8, 255u8].as_slice()),
                "top ±1 margin pixel at x={x} must be white paper"
            );
        }
        assert!(
            row_has_dark_ink(&bot_band, bw, 1),
            "row-1's own │/█ ink stays intact on scanline y=1"
        );
    }

    #[test]
    fn ocr_paper_out_copy_squares_clears_bracketed_copy_button_keeps_l1() {
        let row = "Grok OSS ─[\u{29C9}]─┐ [L1]";
        let cols = u16::try_from(row.chars().count()).expect("row fits u16");
        let area = Rect::new(0, 0, cols, 1);
        let mut buf = Buffer::empty(area);
        let style = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(10, 10, 10));
        buf.set_style(area, style);
        buf.set_string(0, 0, row, style);
        let (w, h, mut pixels) = ratatui_buffer_rgb8(&buf).expect("RGB8");
        binarize_tui_ink(&mut pixels);

        paper_out_horizontal_box_drawing(&mut pixels, w, h);
        let found = paper_out_copy_squares(&mut pixels, w, h);
        assert!(found, "bracketed copy button [⧉] must be detected");

        for (i, ch) in row.chars().enumerate() {
            let origin_x = u32::try_from(i)
                .expect("col fits u32")
                .saturating_mul(CELL_PX_W);
            let bits = cell_ink_bits(&pixels, w, origin_x, 0);
            if matches!(i, 9..=14) {
                // `─`, `[`, `⧉`, `]`, `─`, `┐` must all be paper.
                assert_eq!(
                    bits, [0u8; 16],
                    "copy button/border char {ch:?} at col {i} must be paper"
                );
            } else {
                assert_eq!(
                    bits,
                    glyph_8x16(ch),
                    "non-button char {ch:?} at col {i} (Grok OSS / [L1]) must stay untouched"
                );
            }
        }
    }

    #[test]
    fn recase_tui_chrome_hyphen_space_family_not_soup() {
        assert_eq!(super::recase_tui_chrome("grok-oss"), "Grok OSS");
        assert_eq!(super::recase_tui_chrome("GROK-OSS"), "Grok OSS");
        assert_eq!(super::recase_tui_chrome("GROK OSS"), "Grok OSS");
        assert_eq!(super::recase_tui_chrome("grok oss"), "Grok OSS");
        assert_eq!(super::recase_tui_chrome("Grok OSS"), "Grok OSS");
        let soup = "Co Grokoss Lo erokoss CS erokoss Grok 066 Grok 0GE";
        let got = super::recase_tui_chrome(soup);
        assert_eq!(got, soup, "LSTM soup must not recase; got {got:?}");
        assert!(got.contains("Co Grokoss"), "{got:?}");
        assert!(got.contains("Lo erokoss"), "{got:?}");
        assert!(got.contains("CS erokoss"), "{got:?}");
        assert!(got.contains("Grok 066"), "{got:?}");
        assert!(got.contains("Grok 0GE"), "{got:?}");
        assert!(!got.contains("Grok OSS"), "{got:?}");
    }
}
