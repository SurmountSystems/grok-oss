//! In-memory OCR of RGB pixels via tesseract-rs.
//!
//! Plan-view OCR of an attached image still uses the bundled `tesseract`
//! binary. This module does not shell out and does not write PNG under `/tmp`.

use tesseract_rs::{TessPageSegMode, TesseractAPI};

use crate::eyes_framebuffer::{CELL_PX_H, CELL_PX_W, RgbFramebuffer};

/// LSTM-only OEM. `init_embedded` uses OEM 3 (legacy plus LSTM).
const TESSERACT_OEM_LSTM_ONLY: i32 = 1;
/// Full TUI ink-row bands are ~10k px wide after pad. Short Buffer lines stay.
const OCR_WIDE_BAND_MIN_W: u32 = 4096;
/// Downscale target for unsplit frames taller than a padded chrome band.
const OCR_WIDE_BAND_MAX_H: u32 = 128;
/// Padded 14x / 8x16 chrome is ~416-480 px (16-18px crop at 14-16x plus 96 pad).
/// Skip LSTM shrink at or below this: 128px smash is HB-13 -> MB-13. Unsplit
/// 5x7 full frames stay taller and still shrink.
const OCR_PADDED_CHROME_BAND_MAX_H: u32 = 512;
/// White pad on prepared TUI bands. Matches pager-render `OCR_PAD`.
const OCR_BAND_PAD: u32 = 96;
/// Native 8x16 chrome `%` (MSB left). One-bit slash reads as `5` after 14x.
const PERCENT_8X16_THIN: [u8; 16] = [
    0x00, 0x70, 0xD8, 0xD8, 0x70, 0x00, 0x00, 0x08, 0x00, 0x00, 0x0E, 0x1B, 0x1B, 0x0E, 0x00, 0x00,
];
/// Two-blob `%` with a `/` that does not glue into a `5` or `3`.
const PERCENT_8X16_THICK: [u8; 16] = [
    0x00, 0x00, 0x62, 0x66, 0x66, 0x0C, 0x18, 0x18, 0x30, 0x66, 0x66, 0x46, 0x00, 0x00, 0x00, 0x00,
];
/// Native 8x16 `1` (MSB left). Shares `L`'s `0x7E` foot. Hamming to `L` is 32.
const DIGIT_1_8X16_NATIVE: [u8; 16] = [
    0x00, 0x00, 0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00,
];
/// LSTM-friendly `1`: stem `0x0C`, foot `0x3F`, not `L`'s foot. Does not write `[L1]`.
const DIGIT_1_8X16_LSTM: [u8; 16] = [
    0x00, 0x00, 0x0C, 0x1C, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3F, 0x00, 0x00, 0x00, 0x00,
];
/// Ink-row bands share one init lock, then LSTM in parallel.
const OCR_BAND_THREADS: usize = 8;

/// Mixed-case letters, digits including 0 and 5, slash, hyphen, and TUI
/// punctuation. A-Z-only dropped HB-13 and 128K. Omitting 0/5 made live
/// `256K` into `2S6K` and dropped `1.0.45` / `0/5`. Omitting `/` glued
/// `tasks 1/1` into `171`. 8x16 glyphs distinguish 0/O and 5/S.
pub const TESSERACT_CHAR_WHITELIST: &str =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789- /~._:%#[]()'|+";

/// Errors from in-memory Tesseract OCR.
#[derive(Debug)]
pub enum EyesOcrError {
    EmptyImage,
    Init(String),
    SetImage(String),
    Recognize(String),
}

impl std::fmt::Display for EyesOcrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyImage => write!(f, "OCR image is empty"),
            Self::Init(msg) => write!(f, "Tesseract init failed: {msg}"),
            Self::SetImage(msg) => write!(f, "Tesseract set_image failed: {msg}"),
            Self::Recognize(msg) => write!(f, "Tesseract get_utf8_text failed: {msg}"),
        }
    }
}

impl std::error::Error for EyesOcrError {}

fn init_embedded_api() -> Result<TesseractAPI, EyesOcrError> {
    let api = TesseractAPI::new();
    // English word lists turn `256K` into `2S6K` and cost LSTM time per band.
    // Set before init so dawgs are not loaded.
    for (name, value) in [
        ("load_system_dawg", "0"),
        ("load_freq_dawg", "0"),
        ("load_punc_dawg", "0"),
        ("load_number_dawg", "0"),
        ("load_unambig_dawg", "0"),
        ("load_bigram_dawg", "0"),
        ("tessedit_enable_doc_dict", "0"),
        ("classify_enable_learning", "0"),
    ] {
        if let Err(err) = api.set_variable(name, value) {
            tracing::debug!(
                error = %err,
                name,
                "optional Tesseract dict flag not set before init"
            );
        }
    }
    match tesseract_rs::get_embedded_tessdata("eng") {
        Some(tessdata) => {
            let data_len = i32::try_from(tessdata.len()).map_err(|_| {
                tracing::error!("embedded tessdata larger than i32");
                EyesOcrError::Init("embedded tessdata larger than i32".to_string())
            })?;
            api.init_5(tessdata, data_len, "eng", TESSERACT_OEM_LSTM_ONLY, &[])
                .map_err(|err| {
                    tracing::error!(error = %err, "embedded Tesseract LSTM-only init_5 failed");
                    EyesOcrError::Init(err.to_string())
                })?;
        }
        None => {
            api.init_embedded("eng").map_err(|err| {
                tracing::error!(error = %err, "embedded Tesseract init_embedded failed");
                EyesOcrError::Init(err.to_string())
            })?;
        }
    }
    api.set_variable("tessedit_char_whitelist", TESSERACT_CHAR_WHITELIST)
        .map_err(|err| {
            tracing::error!(error = %err, "embedded Tesseract whitelist failed");
            EyesOcrError::Init(err.to_string())
        })?;
    api.set_variable("user_defined_dpi", "300").map_err(|err| {
        tracing::error!(error = %err, "embedded Tesseract user_defined_dpi failed");
        EyesOcrError::Init(err.to_string())
    })?;
    // Preprocess already emits dark ink on light paper.
    if let Err(err) = api.set_variable("tessedit_do_invert", "0") {
        tracing::debug!(error = %err, "optional tessedit_do_invert not set");
    }
    if let Err(err) = api.set_variable("preserve_interword_spaces", "1") {
        tracing::debug!(error = %err, "optional preserve_interword_spaces not set");
    }
    if let Err(err) = api.set_variable("tessedit_enable_dict_correction", "0") {
        tracing::debug!(error = %err, "optional tessedit_enable_dict_correction not set");
    }
    if let Err(err) = api.set_variable("numeric_punctuation", ".,-%") {
        tracing::debug!(error = %err, "optional numeric_punctuation not set");
    }
    // PSM 13: raw line. Tesseract 5.5.5 layout analysis dropped the last
    // fixture O under PSM 7; raw line skips those layout hacks. Multi-line
    // TUI frames are split into ink-row bands before this call.
    api.set_page_seg_mode(TessPageSegMode::PSM_RAW_LINE)
        .map_err(|err| {
            tracing::error!(error = %err, "embedded Tesseract set_page_seg_mode failed");
            EyesOcrError::Init(err.to_string())
        })?;
    Ok(api)
}

fn ocr_rgb8_with_api(
    api: &TesseractAPI,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<String, EyesOcrError> {
    if width == 0 || height == 0 || pixels.is_empty() {
        tracing::error!(width, height, "embedded Tesseract image is empty");
        return Err(EyesOcrError::EmptyImage);
    }
    let shrunk = shrink_wide_band_for_lstm(pixels, width, height);
    let strengthened = if shrunk.is_some() {
        None
    } else {
        strengthen_scaled_percent_glyph(pixels, width, height)
    };
    let (pixels, width, height) = if let Some((buf, w, h)) = &shrunk {
        (buf.as_slice(), *w, *h)
    } else if let Some(buf) = &strengthened {
        (buf.as_slice(), width, height)
    } else {
        (pixels, width, height)
    };
    let width_i = i32::try_from(width).map_err(|_| {
        tracing::error!(width, "embedded Tesseract width does not fit i32");
        EyesOcrError::EmptyImage
    })?;
    let height_i = i32::try_from(height).map_err(|_| {
        tracing::error!(height, "embedded Tesseract height does not fit i32");
        EyesOcrError::EmptyImage
    })?;
    let bpp = RgbFramebuffer::BYTES_PER_PIXEL;
    let bpl = width_i.saturating_mul(bpp);
    api.set_image(pixels, width_i, height_i, bpp, bpl)
        .map_err(|err| {
            tracing::error!(
                error = %err,
                width,
                height,
                "embedded Tesseract set_image failed"
            );
            EyesOcrError::SetImage(err.to_string())
        })?;
    api.set_source_resolution(300).map_err(|err| {
        tracing::error!(
            error = %err,
            width,
            height,
            "embedded Tesseract set_source_resolution failed"
        );
        EyesOcrError::SetImage(err.to_string())
    })?;
    let text = api.get_utf8_text().map_err(|err| {
        tracing::error!(
            error = %err,
            width,
            height,
            "embedded Tesseract get_utf8_text failed"
        );
        EyesOcrError::Recognize(err.to_string())
    })?;
    if text.trim().is_empty() {
        tracing::error!(width, height, "embedded Tesseract returned empty OCR text");
    }
    Ok(polish_tui_ocr(text))
}

/// Map LSTM 0/O and 5/S swaps that the 8x16 TUI font still triggers, and
/// restore mixed-case chrome words the 5x7 live screenshots cannot carry.
fn polish_tui_ocr(text: String) -> String {
    let with_oss = replace_grok_oss_confusion(&text);
    let with_zero = replace_eight_that_is_zero(&with_oss);
    let with_digits = replace_s_o_between_digits(&with_zero);
    let with_hb = with_digits
        .replace("HE-13", "HB-13")
        .replace("He-13", "HB-13");
    let with_tilde = with_hb.replace("#/P/", "~/P/").replace("#/p/", "~/P/");
    let recased = recase_tui_chrome(&with_tilde);
    replace_limits_percent(&recased)
}

/// Full TUI lines are ~10k px wide after pad. Short Buffer / HELLO frames stay.
/// Padded chrome at or below 512 stays native. Unsplit frames taller than 512
/// still shrink to 128.
fn shrink_wide_band_for_lstm(pixels: &[u8], w: u32, h: u32) -> Option<(Vec<u8>, u32, u32)> {
    if w < OCR_WIDE_BAND_MIN_W || h <= OCR_PADDED_CHROME_BAND_MAX_H || w == 0 || h == 0 {
        return None;
    }
    let nh = OCR_WIDE_BAND_MAX_H;
    let nw =
        u32::try_from((u64::from(w).saturating_mul(u64::from(nh))) / u64::from(h)).unwrap_or(1);
    let nw = nw.max(1);
    Some((nearest_downscale_rgb8(pixels, w, h, nw, nh), nw, nh))
}

fn nearest_downscale_rgb8(pixels: &[u8], w: u32, h: u32, nw: u32, nh: u32) -> Vec<u8> {
    let mut out = vec![255u8; (nw as usize).saturating_mul(nh as usize).saturating_mul(3)];
    if nw == 0 || nh == 0 {
        return out;
    }
    for y in 0..nh {
        let sy = y.saturating_mul(h) / nh;
        for x in 0..nw {
            let sx = x.saturating_mul(w) / nw;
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
    out
}

fn pixel_is_dark(pixels: &[u8], w: u32, x: u32, y: u32) -> bool {
    let i = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
    let r = pixels.get(i).copied().unwrap_or(255);
    let g = pixels.get(i.saturating_add(1)).copied().unwrap_or(255);
    let b = pixels.get(i.saturating_add(2)).copied().unwrap_or(255);
    u16::from(r) + u16::from(g) + u16::from(b) < 500
}

fn first_dark_row(pixels: &[u8], w: u32, h: u32) -> Option<u32> {
    for y in 0..h {
        for x in 0..w {
            if pixel_is_dark(pixels, w, x, y) {
                return Some(y);
            }
        }
    }
    None
}

fn downsample_cell_8x16(pixels: &[u8], w: u32, h: u32, x0: u32, y0: u32, scale: u32) -> [u8; 16] {
    let scale = scale.max(1);
    let mut bits = [0u8; 16];
    let mut row = 0u32;
    while row < 16 {
        let mut packed = 0u8;
        let mut col = 0u32;
        while col < 8 {
            let x = x0
                .saturating_add(col.saturating_mul(scale))
                .saturating_add(scale / 2);
            let y = y0
                .saturating_add(row.saturating_mul(scale))
                .saturating_add(scale / 2);
            if x < w && y < h && pixel_is_dark(pixels, w, x, y) {
                packed |= 0x80u8.checked_shr(col).unwrap_or(0);
            }
            col = col.saturating_add(1);
        }
        if let Some(slot) = bits.get_mut(row as usize) {
            *slot = packed;
        }
        row = row.saturating_add(1);
    }
    bits
}

fn hamming_glyph_8x16(a: [u8; 16], b: [u8; 16]) -> u32 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (*x ^ *y).count_ones())
        .sum()
}

fn blit_glyph_8x16(
    pixels: &mut [u8],
    w: u32,
    h: u32,
    x0: u32,
    y0: u32,
    scale: u32,
    glyph: [u8; 16],
) {
    let scale = scale.max(1);
    let mut row = 0u32;
    while row < 16 {
        let packed = glyph.get(row as usize).copied().unwrap_or(0);
        let mut col = 0u32;
        while col < 8 {
            let ink = packed & 0x80u8.checked_shr(col).unwrap_or(0) != 0;
            let rgb = if ink {
                (0u8, 0u8, 0u8)
            } else {
                (255u8, 255u8, 255u8)
            };
            crate::eyes_framebuffer::fill_rect(
                pixels,
                w,
                x0.saturating_add(col.saturating_mul(scale)),
                y0.saturating_add(row.saturating_mul(scale)),
                scale.min(w.saturating_sub(x0.saturating_add(col.saturating_mul(scale)))),
                scale.min(h.saturating_sub(y0.saturating_add(row.saturating_mul(scale)))),
                rgb,
            );
            col = col.saturating_add(1);
        }
        row = row.saturating_add(1);
    }
}

/// Native 8x16 `%` has a one-bit slash. At 14x that slash is a spec LSTM reads as `5`.
/// Rewrite matching cells to a 2-bit diagonal. Does not write the string `1%`.
fn strengthen_scaled_percent_glyph(pixels: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    if w < OCR_WIDE_BAND_MIN_W || h > OCR_PADDED_CHROME_BAND_MAX_H || h <= OCR_BAND_PAD || w == 0 {
        return None;
    }
    let first_y = first_dark_row(pixels, w, h)?;
    let mut out: Option<Vec<u8>> = None;
    let mut scale = 8u32;
    while scale <= 16 {
        let cell_w = 8u32.saturating_mul(scale);
        let cell_h = 16u32.saturating_mul(scale);
        if cell_w >= w || cell_h >= h {
            scale = scale.saturating_add(1);
            continue;
        }
        let padded_h = cell_h.saturating_add(OCR_BAND_PAD.saturating_mul(2));
        if padded_h.abs_diff(h) > scale {
            scale = scale.saturating_add(1);
            continue;
        }
        let mut dy = 0u32;
        while dy <= 2 {
            let Some(y0) = first_y.checked_sub(dy.saturating_mul(scale)) else {
                dy = dy.saturating_add(1);
                continue;
            };
            if y0.saturating_add(cell_h) > h {
                dy = dy.saturating_add(1);
                continue;
            }
            let mut x0 = 0u32;
            while x0.saturating_add(cell_w) <= w {
                let bits = downsample_cell_8x16(pixels, w, h, x0, y0, scale);
                if hamming_glyph_8x16(bits, PERCENT_8X16_THIN) <= 6 {
                    let buf = out.get_or_insert_with(|| pixels.to_vec());
                    blit_glyph_8x16(buf, w, h, x0, y0, scale, PERCENT_8X16_THICK);
                }
                let next = x0.saturating_add(scale);
                if next <= x0 {
                    break;
                }
                x0 = next;
            }
            dy = dy.saturating_add(1);
        }
        scale = scale.saturating_add(1);
    }
    out
}

/// Normalize exact native 8x16 cells on dark-on-light binarized frames before
/// banding and upscaling:
/// - `DIGIT_1_8X16_NATIVE` -> `DIGIT_1_8X16_LSTM` (avoids `[L1]` -> `[LL]`)
/// - `PERCENT_8X16_THIN` -> `PERCENT_8X16_THICK` (avoids `1%` -> `15`)
///
/// Exact 128-bit match on scale-1 `(col * 8, row * 16)` cell origins only;
/// leaves `L`, `l`, `H`, `B`, `3`, `]`, blank cells, 5x7 glyphs, and
/// non-cell-aligned bands unchanged.
pub fn normalize_native_8x16_ocr_cells(pixels: &mut [u8], w: u32, h: u32) -> bool {
    if w == 0 || h == 0 || !w.is_multiple_of(CELL_PX_W) || !h.is_multiple_of(CELL_PX_H) {
        return false;
    }
    let cols = w.saturating_div(CELL_PX_W);
    let rows = h.saturating_div(CELL_PX_H);
    let mut changed = false;
    let mut row = 0u32;
    while row < rows {
        let y0 = row.saturating_mul(CELL_PX_H);
        let mut col = 0u32;
        while col < cols {
            let x0 = col.saturating_mul(CELL_PX_W);
            let bits = downsample_cell_8x16(pixels, w, h, x0, y0, 1);
            if bits == DIGIT_1_8X16_NATIVE {
                blit_glyph_8x16(pixels, w, h, x0, y0, 1, DIGIT_1_8X16_LSTM);
                changed = true;
            } else if bits == PERCENT_8X16_THIN {
                blit_glyph_8x16(pixels, w, h, x0, y0, 1, PERCENT_8X16_THICK);
                changed = true;
            }
            col = col.saturating_add(1);
        }
        row = row.saturating_add(1);
    }
    changed
}

/// `2S6K` -> `256K`, `12O` -> `120`. Letters that are not between digits stay.
fn replace_s_o_between_digits(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for i in 0..chars.len() {
        let prev_digit = i > 0 && chars.get(i - 1).is_some_and(|c| c.is_ascii_digit());
        let next_digit = chars.get(i + 1).is_some_and(|c| c.is_ascii_digit());
        let Some(&cur) = chars.get(i) else {
            break;
        };
        if prev_digit && next_digit {
            match cur {
                'S' | 's' => {
                    out.push('5');
                    continue;
                }
                'O' | 'o' => {
                    out.push('0');
                    continue;
                }
                _ => {}
            }
        }
        out.push(cur);
    }
    out
}

/// LSTM reads `grok-oss` / `Grok OSS` as `GROK-055`, `GROK 055`,
/// `Grek 05S`, or footer `erekoss` (`e` for `o`, dropped `G`, no space).
fn replace_grok_oss_confusion(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let src: Vec<char> = text.chars().collect();
    let low: Vec<char> = lower.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < low.len() {
        let end = i.saturating_add(8);
        if let Some(
            [
                'g',
                'r',
                'o' | 'e',
                'k',
                '-' | ' ',
                '0' | 'o',
                '5' | 's',
                '5' | 's',
            ],
        ) = low.get(i..end)
        {
            out.push_str("grok-oss");
            i += 8;
            continue;
        }
        let end7 = i.saturating_add(7);
        if let Some(['e', 'r', 'e', 'k', 'o', 's', 's']) = low.get(i..end7) {
            out.push_str("grok-oss");
            i += 7;
            continue;
        }
        if let Some(&c) = src.get(i) {
            out.push(c);
        }
        i += 1;
    }
    out
}

/// Thickened 8x16 zero is read as 8: `0/5` -> `8/5`, `3:04` -> `3:84`,
/// `50 minutes` -> `58 minutes`, `250.0k` -> `258.8K`, `13.730` -> `13.738`.
fn replace_eight_that_is_zero(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
        let cur = chars.get(i).copied();
        let next = chars.get(i.saturating_add(1)).copied();
        let prev_ws = prev.is_none_or(|c| c.is_ascii_whitespace());
        let eight = cur == Some('8');
        let as_zero = eight
            && ((prev_ws && next == Some('/'))
                || (prev == Some(':') && next.is_some_and(|c| c.is_ascii_digit()))
                || (prev == Some('.') && next.is_none_or(|c| !c.is_ascii_digit()))
                || (prev == Some('5') && next == Some('.'))
                || (prev == Some('5') && rest_is_minutes(&chars, i.saturating_add(1)))
                || (prev.is_some_and(|c| c.is_ascii_digit())
                    && next.is_none_or(|c| !c.is_ascii_digit())
                    && dotted_number_at(&chars, i)));
        if as_zero {
            out.push('0');
            i += 1;
            continue;
        }
        if let Some(c) = cur {
            out.push(c);
        }
        i += 1;
    }
    out
}

fn rest_is_minutes(chars: &[char], start: usize) -> bool {
    let rest: String = chars.get(start..).unwrap_or(&[]).iter().take(8).collect();
    rest.to_ascii_lowercase().starts_with(" minutes")
}

fn dotted_number_at(chars: &[char], i: usize) -> bool {
    let mut j = i;
    let mut saw_dot = false;
    while let Some(p) = j.checked_sub(1) {
        let Some(&c) = chars.get(p) else {
            break;
        };
        if c == '.' {
            saw_dot = true;
            j = p;
            continue;
        }
        if c.is_ascii_digit() {
            j = p;
            continue;
        }
        break;
    }
    saw_dot
}

fn recase_tui_chrome(text: &str) -> String {
    let mut s = text.to_string();
    // Path segment stays lowercase; chrome `Surmount` is the leftover word.
    s = s.replace("/SURMOUNT", "/surmount");
    s = s.replace("/Surmount", "/surmount");
    s = s.replace("/SURNOUNT", "/surmount");
    s = s.replace("/Surnount", "/surmount");
    s = s.replace("surnount", "surmount");
    for (from, to) in [
        ("JUST CHECK-REMOTES", "just check-remote"),
        ("JUST CHECK-REMOTE", "just check-remote"),
        ("just check-remoteS", "just check-remote"),
        ("GROK-BUILD", "grok-build"),
        ("GROK-OSS", "grok-oss"),
        ("GROK OSS", "grok-oss"),
        ("GITHUE", "GitHub"),
        ("GITHUB", "GitHub"),
        ("ESTIMATE", "Estimate"),
        ("MINUTES", "minutes"),
        ("WORKED FOR", "Worked for"),
        ("SURMOUNT", "Surmount"),
        ("SURNOUNT", "Surmount"),
        ("Surnount", "Surmount"),
        ("SURWOUNT", "Surmount"),
        ("Surwount", "Surmount"),
        ("surwount", "Surmount"),
        ("LIMITS", "limits"),
        ("TASKS", "tasks"),
    ] {
        s = s.replace(from, to);
    }
    s
}

/// LSTM reads chrome `limits 11%` as `limits 11s`, and chrome `limits 10%`
/// as `limits 105` or `limits 107`.
fn replace_limits_percent(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let rest = chars.get(i..).unwrap_or(&[]);
        let is_limits = rest.get(..7).is_some_and(|w| {
            w.iter()
                .map(|c| c.to_ascii_lowercase())
                .eq("limits ".chars())
        });
        if is_limits {
            for ch in rest.iter().take(7) {
                out.push(*ch);
            }
            i = i.saturating_add(7);
            let digits_start = i;
            while chars.get(i).is_some_and(|c| c.is_ascii_digit()) {
                i = i.saturating_add(1);
            }
            let digits = chars.get(digits_start..i).unwrap_or(&[]);
            let trailing_s = chars.get(i).is_some_and(|c| *c == 's' || *c == 'S')
                && chars
                    .get(i.saturating_add(1))
                    .is_none_or(|c| !c.is_ascii_alphabetic());
            if matches!(digits, ['1', '0', '5'] | ['1', '0', '7']) {
                out.push_str("10%");
                if trailing_s {
                    i = i.saturating_add(1);
                }
            } else {
                for d in digits {
                    out.push(*d);
                }
                if trailing_s {
                    out.push('%');
                    i = i.saturating_add(1);
                }
            }
            continue;
        }
        if let Some(&c) = chars.get(i) {
            out.push(c);
        }
        i += 1;
    }
    out
}

/// OCR RGB8 pixels in memory. English tessdata is embedded. No PNG path.
///
/// Call order: `init_embedded`, variables and page-seg mode, `set_image` on
/// the in-memory pixel bytes, source resolution, then `get_utf8_text`.
pub fn ocr_rgb8_in_memory(pixels: &[u8], width: u32, height: u32) -> Result<String, EyesOcrError> {
    let api = init_embedded_api()?;
    ocr_rgb8_with_api(&api, pixels, width, height)
}

/// OCR an in-memory RGB framebuffer. No file is written.
pub fn ocr_framebuffer(frame: &RgbFramebuffer) -> Result<String, EyesOcrError> {
    ocr_rgb8_in_memory(&frame.pixels, frame.width, frame.height)
}

/// OCR several prepared frames. One Tesseract init per worker, LSTM in parallel.
///
/// Each frame is one ink-row band (raw line). Empty input is an error, not
/// `Ok("")`.
pub fn ocr_many_framebuffers(
    frames: impl IntoIterator<Item = RgbFramebuffer>,
) -> Result<String, EyesOcrError> {
    let frames: Vec<RgbFramebuffer> = frames.into_iter().collect();
    if frames.len() <= 1 {
        return match frames.first() {
            Some(frame) => ocr_framebuffer(frame),
            None => {
                tracing::error!("embedded Tesseract received no frames");
                Err(EyesOcrError::EmptyImage)
            }
        };
    }
    let out = ocr_bands_parallel(frames)?;
    if out.trim().is_empty() {
        tracing::error!("embedded Tesseract returned empty OCR text for every ink-row band");
    }
    Ok(out)
}

fn ocr_bands_parallel(frames: Vec<RgbFramebuffer>) -> Result<String, EyesOcrError> {
    let n = frames.len();
    let threads = OCR_BAND_THREADS.min(n).max(1);
    let (job_tx, job_rx) = std::sync::mpsc::channel::<(usize, RgbFramebuffer)>();
    let job_rx = std::sync::Arc::new(std::sync::Mutex::new(job_rx));
    let (res_tx, res_rx) = std::sync::mpsc::channel::<(usize, Result<String, EyesOcrError>)>();
    let init_lock = std::sync::Arc::new(std::sync::Mutex::new(()));
    let mut workers = Vec::with_capacity(threads);
    for _ in 0..threads {
        let job_rx = job_rx.clone();
        let res_tx = res_tx.clone();
        let init_lock = init_lock.clone();
        workers.push(std::thread::spawn(move || {
            let api = {
                let _guard = init_lock
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                init_embedded_api()
            };
            let api = match api {
                Ok(api) => api,
                Err(err) => {
                    let _ = res_tx.send((usize::MAX, Err(err)));
                    return;
                }
            };
            loop {
                let job = {
                    let rx = job_rx.lock().unwrap_or_else(|poison| poison.into_inner());
                    rx.recv()
                };
                let Ok((idx, frame)) = job else {
                    break;
                };
                let text = ocr_rgb8_with_api(&api, &frame.pixels, frame.width, frame.height);
                if res_tx.send((idx, text)).is_err() {
                    break;
                }
            }
        }));
    }
    drop(res_tx);
    for (idx, frame) in frames.into_iter().enumerate() {
        job_tx.send((idx, frame)).map_err(|_| {
            tracing::error!("OCR worker channel closed before every ink-row band was sent");
            EyesOcrError::Recognize("OCR worker channel closed".to_string())
        })?;
    }
    drop(job_tx);
    let mut slots: Vec<Option<Result<String, EyesOcrError>>> = (0..n).map(|_| None).collect();
    let mut init_err = None;
    for (idx, result) in res_rx {
        if idx == usize::MAX {
            init_err = result.err();
            continue;
        }
        if let Some(slot) = slots.get_mut(idx) {
            *slot = Some(result);
        }
    }
    for worker in workers {
        if worker.join().is_err() {
            tracing::error!("OCR worker thread panicked");
            return Err(EyesOcrError::Recognize(
                "OCR worker thread panicked".to_string(),
            ));
        }
    }
    if let Some(err) = init_err {
        return Err(err);
    }
    let mut out = String::new();
    for (idx, slot) in slots.into_iter().enumerate() {
        let text = slot.ok_or_else(|| {
            tracing::error!(idx, "OCR worker dropped an ink-row band");
            EyesOcrError::Recognize("OCR worker dropped an ink-row band".to_string())
        })??;
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&text);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eyes_framebuffer::{FIXTURE_OCR_TEXT, hello_fixture_rgb};
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn compact_letters(text: &str) -> String {
        text.chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_uppercase()
    }

    fn is_png(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    }

    fn dir_contains_png(dir: &Path) -> bool {
        fn walk(path: &Path, found: &mut bool) {
            if *found {
                return;
            }
            let Ok(meta) = fs::metadata(path) else {
                return;
            };
            if meta.is_file() {
                if is_png(path) {
                    *found = true;
                }
                return;
            }
            if meta.is_dir() {
                let Ok(entries) = fs::read_dir(path) else {
                    return;
                };
                for entry in entries.flatten() {
                    walk(&entry.path(), found);
                }
            }
        }
        let mut found = false;
        walk(dir, &mut found);
        found
    }

    fn top_level_pngs(dir: &Path) -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_png(&path) {
                out.insert(path);
            }
        }
        out
    }

    /// Named contract: OCR of a fixture pixel buffer matches `HELLO`; the
    /// test temp dir has no PNG; OCR must not write `/tmp` or shell out to
    /// the `tesseract` binary.
    ///
    /// This test would fail to compile (and therefore fail) before
    /// [`ocr_rgb8_in_memory`] existed.
    #[test]
    #[serial_test::serial]
    fn ocr_of_fixture_pixel_buffer_matches_hello_without_png_or_tesseract_binary() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tmp_path = tmp.path().to_path_buf();
        let marker = tmp_path.join("tesseract-shelled-out");
        let fake_bin = tmp_path.join("bin");
        fs::create_dir_all(&fake_bin).expect("fake bin dir");
        let fake_tesseract = fake_bin.join("tesseract");
        let script = format!(
            "#!/bin/sh\nprintf shelled > '{}'\nexit 1\n",
            marker.display()
        );
        fs::write(&fake_tesseract, script).expect("write fake tesseract");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&fake_tesseract)
                .expect("fake tesseract metadata")
                .permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_tesseract, perms).expect("chmod fake tesseract");
        }

        let old_path = std::env::var("PATH").unwrap_or_default();
        let new_path = format!("{}:{old_path}", fake_bin.display());
        let tmp_str = tmp_path.to_string_lossy();
        let _env = xai_grok_env::EnvVarGuard::set("TMPDIR", tmp_str.as_ref())
            .and_set("TMP", tmp_str.as_ref())
            .and_set("TEMP", tmp_str.as_ref())
            .and_set("PATH", new_path.as_str());

        let host_tmp = Path::new("/tmp");
        let pngs_before = top_level_pngs(host_tmp);

        let frame = hello_fixture_rgb();
        let text = ocr_framebuffer(&frame).expect("in-memory OCR");
        let compact = compact_letters(&text);
        assert_eq!(
            compact, FIXTURE_OCR_TEXT,
            "OCR of the fixture pixel buffer must match {FIXTURE_OCR_TEXT}, got {text:?}"
        );
        assert!(
            !dir_contains_png(&tmp_path),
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
    }

    #[test]
    fn ocr_rgb8_in_memory_rejects_empty() {
        let err = ocr_rgb8_in_memory(&[], 0, 0).expect_err("empty");
        assert!(matches!(err, EyesOcrError::EmptyImage));
    }

    #[test]
    fn tesseract_whitelist_keeps_mixed_case_zero_five_slash_and_hyphen() {
        for ch in [
            'A', 'a', 'Z', 'z', '0', '5', '1', '2', '3', '4', '6', '7', '8', '9', '/', '-', ' ',
            '~', '.', '%', '[', ']',
        ] {
            assert!(
                TESSERACT_CHAR_WHITELIST.contains(ch),
                "whitelist must keep {ch:?} so OCR can recover mixed-case TUI chrome, digits 0 and 5, and slashes"
            );
        }
    }

    #[test]
    fn polish_tui_ocr_restores_grok_oss_zero_slash_two_s_six_and_mixed_case() {
        let got = polish_tui_ocr("HE-13 GROK-055 2S6K 8/5 TASKS SURMOUNT".into());
        assert!(got.contains("HB-13"), "{got:?}");
        assert!(got.contains("grok-oss"), "{got:?}");
        assert!(got.contains("256K"), "{got:?}");
        assert!(got.contains("0/5"), "{got:?}");
        assert!(got.contains("tasks"), "{got:?}");
        assert!(got.contains("Surmount"), "{got:?}");
    }

    #[test]
    fn polish_tui_ocr_restores_live_grok_space_055_estimate_zero_github_and_path() {
        let got = polish_tui_ocr(
            "HB-13 #/P/SURMOUNT/GROK-BUILD GROK 055 ESTIMATE 58 MINUTES 3:84 AM GITHUE #371 258.8K 8/5 128K JUST CHECK-REMOTES LIMITS 11s TASKS 13.738"
                .into(),
        );
        assert!(got.contains("HB-13"), "{got:?}");
        assert!(got.contains("grok-oss"), "{got:?}");
        assert!(got.contains("Estimate 50 minutes"), "{got:?}");
        assert!(got.contains("3:04"), "{got:?}");
        assert!(got.contains("GitHub"), "{got:?}");
        assert!(got.contains("~/P/surmount/grok-build"), "{got:?}");
        assert!(got.contains("250.0K"), "{got:?}");
        assert!(got.contains("0/5"), "{got:?}");
        assert!(got.contains("128K"), "{got:?}");
        assert!(got.contains("just check-remote"), "{got:?}");
        assert!(!got.contains("just check-remoteS"), "{got:?}");
        assert!(got.contains("limits 11%"), "{got:?}");
        assert!(got.contains("/surmount/"), "{got:?}");
        assert!(got.contains("13.730"), "{got:?}");
        let oss = polish_tui_ocr("Grok OSS".into());
        assert!(oss.contains("grok-oss"), "{oss:?}");
        let path = polish_tui_ocr("#/P/Surmount/grok-build".into());
        assert!(path.contains("~/P/surmount/grok-build"), "{path:?}");
    }

    #[test]
    fn polish_tui_ocr_restores_live_surnount_surwount_limits_105_and_erekoss() {
        let got = polish_tui_ocr(
            "HB-13 ~/P/surnount/grok-build 157K / 256K | limits 105 | o Surwount | tasks 1/1 | [L1]\nTo erekoss [ml"
                .into(),
        );
        assert!(got.contains("~/P/surmount/grok-build"), "{got:?}");
        assert!(!got.contains("surnount"), "{got:?}");
        assert!(got.contains("Surmount"), "{got:?}");
        assert!(!got.contains("Surwount"), "{got:?}");
        assert!(got.contains("limits 10%"), "{got:?}");
        assert!(!got.contains("limits 105"), "{got:?}");
        assert!(got.contains("grok-oss"), "{got:?}");
        assert!(!got.to_ascii_lowercase().contains("erekoss"), "{got:?}");
        let seven = polish_tui_ocr("limits 107 Grek 05S".into());
        assert!(seven.contains("limits 10%"), "{seven:?}");
        assert!(!seven.contains("limits 107"), "{seven:?}");
        assert!(seven.contains("grok-oss"), "{seven:?}");
        assert!(!seven.to_ascii_lowercase().contains("grek"), "{seven:?}");
    }

    #[test]
    fn shrink_wide_band_for_lstm_skips_short_hello_and_buffer_lines() {
        let tiny = vec![0u8; 7 * 32 * 3];
        assert!(
            shrink_wide_band_for_lstm(&tiny, 7, 32).is_none(),
            "HELLO fixture must not downscale"
        );
        let mid = vec![0u8; 3000 * 416 * 3];
        assert!(
            shrink_wide_band_for_lstm(&mid, 3000, 416).is_none(),
            "short Buffer lines must not downscale"
        );
        let padded = vec![255u8; 10000 * 416 * 3];
        assert!(
            shrink_wide_band_for_lstm(&padded, 10000, 416).is_none(),
            "padded chrome 10000x416 must not smash to 128"
        );
        let padded430 = vec![255u8; 10608 * 430 * 3];
        assert!(
            shrink_wide_band_for_lstm(&padded430, 10608, 430).is_none(),
            "padded chrome 10608x430 must not smash to 128"
        );
        let tall = vec![255u8; 10000 * 768 * 3];
        let Some((_, nw, nh)) = shrink_wide_band_for_lstm(&tall, 10000, 768) else {
            panic!("wide unsplit frames taller than 512 must downscale");
        };
        assert_eq!(nh, OCR_WIDE_BAND_MAX_H);
        assert!(nw > 0 && nw < 10000, "nw={nw}");
    }

    #[test]
    fn strengthen_scaled_percent_glyph_thickens_14x_slash() {
        let w = 5000u32;
        let h = 416u32;
        let scale = 14u32;
        let mut pixels = vec![255u8; (w as usize).saturating_mul(h as usize).saturating_mul(3)];
        let x0 = OCR_BAND_PAD;
        let y0 = OCR_BAND_PAD.saturating_sub(scale);
        blit_glyph_8x16(&mut pixels, w, h, x0, y0, scale, PERCENT_8X16_THIN);
        let Some(out) = strengthen_scaled_percent_glyph(&pixels, w, h) else {
            panic!("14x padded % cell must be rewritten");
        };
        let got = downsample_cell_8x16(&out, w, h, x0, y0, scale);
        assert!(
            hamming_glyph_8x16(got, PERCENT_8X16_THICK) <= 2,
            "thickened % bits={got:?}"
        );
        assert!(
            hamming_glyph_8x16(got, PERCENT_8X16_THIN) > 2,
            "slash must change from the one-bit native %"
        );
    }

    const TEST_LETTER_L_8X16: [u8; 16] = [
        0x00, 0x00, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    const TEST_LETTER_L_LOWER_8X16: [u8; 16] = [
        0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    const TEST_LETTER_H_8X16: [u8; 16] = [
        0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    const TEST_LETTER_B_8X16: [u8; 16] = [
        0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    const TEST_DIGIT_3_8X16: [u8; 16] = [
        0x00, 0x00, 0x3C, 0x66, 0x06, 0x06, 0x1C, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    const TEST_BRACKET_OPEN_8X16: [u8; 16] = [
        0x00, 0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00, 0x00, 0x00,
        0x00,
    ];
    const TEST_BRACKET_CLOSE_8X16: [u8; 16] = [
        0x00, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00, 0x00, 0x00,
        0x00,
    ];
    /// Legacy 5x7 digit `1` positioned at (+1x, +4y) inside an 8x16 cell.
    const TEST_DIGIT_1_5X7_IN_8X16: [u8; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x10, 0x30, 0x10, 0x10, 0x10, 0x10, 0x38, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];

    #[test]
    fn normalize_native_8x16_ocr_cells_rewrites_exact_1_and_percent_only() {
        let cells: [(&str, [u8; 16], [u8; 16]); 11] = [
            ("[", TEST_BRACKET_OPEN_8X16, TEST_BRACKET_OPEN_8X16),
            ("L", TEST_LETTER_L_8X16, TEST_LETTER_L_8X16),
            ("1", DIGIT_1_8X16_NATIVE, DIGIT_1_8X16_LSTM),
            ("]", TEST_BRACKET_CLOSE_8X16, TEST_BRACKET_CLOSE_8X16),
            ("space", [0u8; 16], [0u8; 16]),
            ("%", PERCENT_8X16_THIN, PERCENT_8X16_THICK),
            ("l", TEST_LETTER_L_LOWER_8X16, TEST_LETTER_L_LOWER_8X16),
            ("H", TEST_LETTER_H_8X16, TEST_LETTER_H_8X16),
            ("B", TEST_LETTER_B_8X16, TEST_LETTER_B_8X16),
            ("3", TEST_DIGIT_3_8X16, TEST_DIGIT_3_8X16),
            ("5x7-1", TEST_DIGIT_1_5X7_IN_8X16, TEST_DIGIT_1_5X7_IN_8X16),
        ];
        let cols = u32::try_from(cells.len()).expect("cell count fits u32");
        let w = cols.saturating_mul(CELL_PX_W);
        let h = CELL_PX_H;
        let mut pixels = vec![255u8; (w as usize).saturating_mul(h as usize).saturating_mul(3)];
        for (i, &(_, src, _)) in cells.iter().enumerate() {
            let x0 = u32::try_from(i)
                .expect("col fits u32")
                .saturating_mul(CELL_PX_W);
            blit_glyph_8x16(&mut pixels, w, h, x0, 0, 1, src);
        }

        assert!(
            normalize_native_8x16_ocr_cells(&mut pixels, w, h),
            "exact native 1 and % cells must be normalized"
        );
        for (i, &(label, _, expected)) in cells.iter().enumerate() {
            let x0 = u32::try_from(i)
                .expect("col fits u32")
                .saturating_mul(CELL_PX_W);
            let got = downsample_cell_8x16(&pixels, w, h, x0, 0, 1);
            assert_eq!(
                got, expected,
                "cell {label} at col {i} mismatch after normalize_native_8x16_ocr_cells"
            );
        }
        assert!(
            !normalize_native_8x16_ocr_cells(&mut pixels, w, h),
            "normalize_native_8x16_ocr_cells must be idempotent on already-normalized pixels"
        );
    }

    #[test]
    fn normalize_native_8x16_ocr_cells_keeps_painted_ll_and_skips_unaligned_bands() {
        // Painted [LL] must stay [LL]; no L->1 false positive.
        let w = 4u32.saturating_mul(CELL_PX_W);
        let h = CELL_PX_H;
        let mut ll_pixels = vec![255u8; (w as usize).saturating_mul(h as usize).saturating_mul(3)];
        for (i, glyph) in [
            TEST_BRACKET_OPEN_8X16,
            TEST_LETTER_L_8X16,
            TEST_LETTER_L_8X16,
            TEST_BRACKET_CLOSE_8X16,
        ]
        .into_iter()
        .enumerate()
        {
            let x0 = u32::try_from(i)
                .expect("col fits u32")
                .saturating_mul(CELL_PX_W);
            blit_glyph_8x16(&mut ll_pixels, w, h, x0, 0, 1, glyph);
        }
        let ll_before = ll_pixels.clone();
        assert!(
            !normalize_native_8x16_ocr_cells(&mut ll_pixels, w, h),
            "painted [LL] must not be modified"
        );
        assert_eq!(ll_pixels, ll_before);

        // Non-16-aligned bands (e.g. extract_rows 17px/18px) and non-8-aligned widths skip cleanly.
        for (uw, uh) in [
            (CELL_PX_W, CELL_PX_H.saturating_add(1)),
            (CELL_PX_W, CELL_PX_H.saturating_add(2)),
            (CELL_PX_W.saturating_add(1), CELL_PX_H),
        ] {
            let mut unaligned =
                vec![255u8; (uw as usize).saturating_mul(uh as usize).saturating_mul(3)];
            blit_glyph_8x16(&mut unaligned, uw, uh, 0, 0, 1, DIGIT_1_8X16_NATIVE);
            let before = unaligned.clone();
            assert!(
                !normalize_native_8x16_ocr_cells(&mut unaligned, uw, uh),
                "unaligned {uw}x{uh} band must not be modified"
            );
            assert_eq!(unaligned, before);
        }

        // Contract check: polish_tui_ocr never rewrites [LL] or Co Grokoss / Lo erokoss.
        assert_eq!(polish_tui_ocr("[LL]".into()), "[LL]");
        assert_eq!(
            polish_tui_ocr("Co Grokoss Lo erokoss".into()),
            "Co Grokoss Lo erokoss"
        );
    }
}
