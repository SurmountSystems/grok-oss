//! In-memory RGB framebuffer and PNG helpers for Enki Eyes.

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};

use crate::eyes_tesseract::EyesOcrError;

/// Pixel width of one terminal cell.
pub const CELL_PX_W: u32 = 8;
/// Pixel height of one terminal cell.
pub const CELL_PX_H: u32 = 16;

/// PNG magic header (`\x89PNG\r\n\x1a\n`).
pub const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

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

/// Encode raw RGB8 pixels as PNG bytes.
pub fn encode_rgb8_png(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    encoder
        .write_image(pixels, width, height, ExtendedColorType::Rgb8)
        .map_err(|err| err.to_string())?;
    Ok(out)
}

/// Encode an [`RgbFramebuffer`] as PNG bytes.
pub fn encode_framebuffer_png(frame: &RgbFramebuffer) -> Result<Vec<u8>, String> {
    if frame.width == 0 || frame.height == 0 || frame.pixels.is_empty() {
        return Err(EyesFramebufferError::EmptyBuffer.to_string());
    }
    encode_rgb8_png(&frame.pixels, frame.width, frame.height)
}

/// Decode PNG bytes into an in-memory [`RgbFramebuffer`].
pub fn decode_png_to_rgb(png: &[u8]) -> Result<RgbFramebuffer, EyesOcrError> {
    if !png.starts_with(PNG_MAGIC) {
        tracing::error!("OCR PNG is missing the PNG magic header");
        return Err(EyesOcrError::EmptyImage);
    }
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|err| {
            tracing::error!(error = %err, "OCR PNG decode failed");
            EyesOcrError::SetImage(err.to_string())
        })?
        .to_rgb8();
    let width = img.width();
    let height = img.height();
    let pixels = img.into_raw();
    if width == 0 || height == 0 || pixels.is_empty() {
        tracing::error!(width, height, "OCR PNG decoded to an empty RGB frame");
        return Err(EyesOcrError::EmptyImage);
    }
    Ok(RgbFramebuffer {
        width,
        height,
        pixels,
    })
}

/// Fill a rectangle in an RGB8 pixel buffer.
pub fn fill_rect(
    pixels: &mut [u8],
    img_w: u32,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    rgb: (u8, u8, u8),
) {
    for y in y0..y0.saturating_add(h) {
        for x in x0..x0.saturating_add(w) {
            put_pixel(pixels, img_w, x, y, rgb);
        }
    }
}

/// Write one RGB8 pixel if `(x, y)` lies within `pixels`.
pub fn put_pixel(pixels: &mut [u8], img_w: u32, x: u32, y: u32, rgb: (u8, u8, u8)) {
    let i = ((y.saturating_mul(img_w).saturating_add(x)).saturating_mul(3)) as usize;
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

/// Paint a scaled 5x7 bitmap glyph into an RGB8 pixel buffer.
pub fn paint_glyph_scaled(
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
                    origin_x.saturating_add(col.saturating_mul(scale)),
                    origin_y.saturating_add((row as u32).saturating_mul(scale)),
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
    fn encode_and_decode_png_round_trips_rgb_framebuffer() {
        let frame = RgbFramebuffer {
            width: 2,
            height: 2,
            pixels: vec![
                255, 0, 0, 0, 255, 0, // row 0
                0, 0, 255, 12, 34, 56, // row 1
            ],
        };
        let png = encode_framebuffer_png(&frame).expect("encode PNG");
        assert!(png.starts_with(PNG_MAGIC));
        let decoded = decode_png_to_rgb(&png).expect("decode PNG");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn decode_png_to_rgb_rejects_non_png_magic() {
        let err = decode_png_to_rgb(b"not a png").expect_err("must reject invalid magic");
        assert!(matches!(err, EyesOcrError::EmptyImage));
    }
}
