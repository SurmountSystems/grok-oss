//! Screenshot glyphs must keep mixed case, slashes, 0, and 5.
//!
//! The 5x7 bitmap painted every letter as its capital and painted unknown
//! chrome as a filled mid-block (the diamond tofu on live grok-oss frames).
//! These tests inspect PNG pixels of a mixed-case Buffer. They are not
//! Tesseract contracts.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use xai_grok_pager_render::tui_screenshot::{
    CELL_PX_H, CELL_PX_W, PNG_MAGIC, encode_ratatui_buffer_as_png,
};

/// Copied from `/home/hunter/.agents/reports/sudax-ocr-accuracy-live/screen.png`.
/// Same bytes as that live 1.0.45 capture (all-caps 5x7 plus diamond tofu).
const LIVE_SUDAX_OCR_ACCURACY_PNG: &[u8] =
    include_bytes!("fixtures/dark_tui_hb13_live_sudax_ocr_accuracy.png");

/// First TOON row of that live capture (93 cells).
const FIRST_TOON_ROW: &str = " HB-13 ~/P/surmount/grok-build      142K / 256K \u{2502} limits 12% \u{2502} \u{25C9} Surmount \u{2502} tasks 1/1 \u{2502} [L1] ";

const INK_MIN: u8 = 64;

/// 8x16 mask of the old 5x7 filled mid-block (pad 1x, 4y). Live chrome that
/// is not in that tiny font (tilde, box drawing, brackets) became this.
fn diamond_tofu_mask() -> [u8; 16] {
    [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x38, 0x38, 0x38, 0x38, 0x38, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ]
}

fn dark_line(text: &str) -> Buffer {
    let width = u16::try_from(text.chars().count()).expect("line width fits u16");
    let area = Rect::new(0, 0, width, 1);
    let mut buf = Buffer::empty(area);
    let style = Style::default()
        .fg(Color::Rgb(220, 220, 220))
        .bg(Color::Rgb(10, 10, 10));
    buf.set_style(area, style);
    buf.set_string(0, 0, text, style);
    buf
}

fn encode_png_rgb(buf: &Buffer) -> image::RgbImage {
    let png = encode_ratatui_buffer_as_png(buf).expect("encode screenshot PNG");
    assert!(
        png.starts_with(PNG_MAGIC),
        "screenshot must be a PNG, got first {:?}",
        png.get(..png.len().min(8))
    );
    image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .expect("screenshot PNG decodes")
        .to_rgb8()
}

fn cell_mask(img: &image::RgbImage, col: u32) -> [u8; 16] {
    cell_mask_at(img, col, 0)
}

fn cell_mask_at(img: &image::RgbImage, col: u32, row: u32) -> [u8; 16] {
    let mut mask = [0u8; 16];
    let x0 = col.saturating_mul(CELL_PX_W);
    let y0 = row.saturating_mul(CELL_PX_H);
    for y in 0..CELL_PX_H {
        let mut bits = 0u8;
        for x in 0..CELL_PX_W {
            let px = img.get_pixel(x0.saturating_add(x), y0.saturating_add(y));
            let bright = px.0.iter().copied().max().unwrap_or(0);
            if bright >= INK_MIN {
                bits |= 1 << (7u32.saturating_sub(x));
            }
        }
        if let Some(slot) = mask.get_mut(y as usize) {
            *slot = bits;
        }
    }
    mask
}

fn decode_png_rgb(png: &[u8]) -> image::RgbImage {
    assert!(
        png.starts_with(PNG_MAGIC),
        "fixture must be a PNG, got first {:?}",
        png.get(..png.len().min(8))
    );
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("PNG decodes")
        .to_rgb8()
}

fn mask_at(img: &image::RgbImage, text: &str, ch: char) -> [u8; 16] {
    let col = u32::try_from(text.chars().position(|c| c == ch).expect("char in line"))
        .expect("column fits u32");
    cell_mask(img, col)
}

fn first_ink_row(mask: &[u8; 16]) -> Option<usize> {
    mask.iter().position(|bits| *bits != 0)
}

fn last_ink_row(mask: &[u8; 16]) -> Option<usize> {
    mask.iter().rposition(|bits| *bits != 0)
}

fn ink_row_span(mask: &[u8; 16]) -> u32 {
    match (first_ink_row(mask), last_ink_row(mask)) {
        (Some(a), Some(b)) => u32::try_from(b.saturating_sub(a).saturating_add(1)).unwrap_or(0),
        _ => 0,
    }
}

fn ink_count(mask: &[u8; 16]) -> u32 {
    mask.iter().map(|bits| bits.count_ones()).sum()
}

/// PNG of mixed-case cells must keep lowercase shapes, not reprint capitals.
#[test]
fn screenshot_png_preserves_mixed_case_glyphs() {
    let text = "AaGgSs";
    let img = encode_png_rgb(&dark_line(text));
    assert_eq!(
        (img.width(), img.height()),
        (
            u32::from(u16::try_from(text.len()).expect("width")) * CELL_PX_W,
            CELL_PX_H
        ),
        "one 8x16 cell per character"
    );

    let a_upper = mask_at(&img, text, 'A');
    let a_lower = mask_at(&img, text, 'a');
    let g_upper = mask_at(&img, text, 'G');
    let g_lower = mask_at(&img, text, 'g');
    let s_upper = mask_at(&img, text, 'S');
    let s_lower = mask_at(&img, text, 's');

    assert_ne!(
        a_upper, a_lower,
        "A and a must be different ink; all-caps 5x7 reprint is the GitHub #370 miss"
    );
    assert_ne!(g_upper, g_lower, "G and g must be different ink");
    assert_ne!(s_upper, s_lower, "S and s must be different ink");

    let a_top = first_ink_row(&a_upper).expect("A has ink");
    let a_low_top = first_ink_row(&a_lower).expect("a has ink");
    assert!(
        a_top < a_low_top,
        "uppercase A must start above lowercase a (x-height), A first={a_top} a first={a_low_top}"
    );

    let g_bottom = last_ink_row(&g_upper).expect("G has ink");
    let g_low_bottom = last_ink_row(&g_lower).expect("g has ink");
    assert!(
        g_low_bottom > g_bottom,
        "lowercase g must have a descender below G, G last={g_bottom} g last={g_low_bottom}"
    );

    assert!(
        ink_count(&a_lower) >= 8,
        "lowercase a must keep real ink, not an empty cell, count={}",
        ink_count(&a_lower)
    );
}

/// Dark Buffer PNG must keep lowercase, a tall slash, and distinct 0/5 glyphs.
#[test]
fn ocr_dark_buffer_preserves_lowercase_slashes_and_zero_five() {
    let text = "HB-13 ~/P/surmount 0/5 OSos [L1]";
    let img = encode_png_rgb(&dark_line(text));
    let tofu = diamond_tofu_mask();

    let h = mask_at(&img, text, 'H');
    let s_lower = mask_at(&img, text, 's');
    let slash = mask_at(&img, text, '/');
    let tilde = mask_at(&img, text, '~');
    let zero = mask_at(&img, text, '0');
    let five = mask_at(&img, text, '5');
    let o_upper = mask_at(&img, text, 'O');
    let s_upper = mask_at(&img, text, 'S');
    let bracket = mask_at(&img, text, '[');

    assert_ne!(
        h, s_lower,
        "H (uppercase) must not be the same bitmap as s in surmount"
    );
    assert_ne!(
        s_lower, s_upper,
        "s in surmount must not reprint S; mixed case must survive Buffer to PNG"
    );

    assert!(
        ink_count(&slash) >= 8,
        "slash must keep ink, not drop out, count={}",
        ink_count(&slash)
    );
    assert_ne!(
        slash, tofu,
        "slash must not be the filled mid-block diamond tofu"
    );
    let slash_span = ink_row_span(&slash);
    assert!(
        slash_span >= 12,
        "slash must span most of the 8x16 cell so OCR can see it, span={slash_span}"
    );

    assert!(
        ink_count(&zero) >= 8,
        "digit 0 must keep ink, count={}",
        ink_count(&zero)
    );
    assert!(
        ink_count(&five) >= 8,
        "digit 5 must keep ink, count={}",
        ink_count(&five)
    );
    assert_ne!(zero, o_upper, "digit 0 must not be the letter O");
    assert_ne!(five, s_upper, "digit 5 must not be the letter S");
    assert_ne!(five, s_lower, "digit 5 must not be lowercase s");

    assert_ne!(
        tilde, tofu,
        "tilde must be a real glyph, not diamond tofu (live ~/P/ path lost the slash and tilde)"
    );
    assert_ne!(
        bracket, tofu,
        "[L1] brackets must not be diamond tofu (live OCR turned [L1] into aLin)"
    );
    assert!(
        ink_count(&tilde) >= 4,
        "tilde must keep ink, count={}",
        ink_count(&tilde)
    );
    assert!(
        ink_count(&bracket) >= 4,
        "open bracket must keep ink, count={}",
        ink_count(&bracket)
    );
}

/// Saved live PNG is the 93x48 8x16 capture. Re-encoding that first row must
/// not reprint the 5x7 all-caps diamond-tofu glyphs still in the file.
#[test]
fn screenshot_saved_png_and_first_row_buffer_keep_case_not_diamond() {
    assert_eq!(
        FIRST_TOON_ROW.chars().count(),
        93,
        "first TOON row is 93 cells"
    );
    let saved = decode_png_rgb(LIVE_SUDAX_OCR_ACCURACY_PNG);
    assert_eq!(
        (saved.width(), saved.height()),
        (93 * CELL_PX_W, 48 * CELL_PX_H),
        "saved live PNG must be the 93x48 cell 8x16 grok-oss TUI screenshot"
    );

    let tofu = diamond_tofu_mask();
    let saved_tilde = cell_mask_at(&saved, 7, 0);
    let saved_bracket = cell_mask_at(&saved, 88, 0);
    assert_eq!(
        saved_tilde, tofu,
        "live 1.0.45 capture painted ~ as filled mid-block tofu (GitHub #370)"
    );
    assert_eq!(
        saved_bracket, tofu,
        "live 1.0.45 capture painted [ as filled mid-block tofu (OCR turned [L1] into aLin)"
    );

    let img = encode_png_rgb(&dark_line(FIRST_TOON_ROW));
    assert_eq!(
        (img.width(), img.height()),
        (93 * CELL_PX_W, CELL_PX_H),
        "one 8x16 cell per first-row character"
    );

    let h = mask_at(&img, FIRST_TOON_ROW, 'H');
    let b = mask_at(&img, FIRST_TOON_ROW, 'B');
    let e = encode_png_rgb(&dark_line("E"));
    let e_mask = cell_mask(&e, 0);
    assert_ne!(b, e_mask, "B must not be E; 5x7 made HB-13 OCR as HE-13");

    let s_upper = mask_at(&img, FIRST_TOON_ROW, 'S');
    let s_lower = mask_at(&img, FIRST_TOON_ROW, 's');
    assert_ne!(
        s_upper, s_lower,
        "Surmount S and surmount s must stay different ink"
    );
    let s_top = first_ink_row(&s_upper).expect("S has ink");
    let s_low_top = first_ink_row(&s_lower).expect("s has ink");
    assert!(
        s_top < s_low_top,
        "uppercase S must start above lowercase s, S first={s_top} s first={s_low_top}"
    );

    let tilde = mask_at(&img, FIRST_TOON_ROW, '~');
    let slash = mask_at(&img, FIRST_TOON_ROW, '/');
    let five = mask_at(&img, FIRST_TOON_ROW, '5');
    let bracket = mask_at(&img, FIRST_TOON_ROW, '[');
    let bar = mask_at(&img, FIRST_TOON_ROW, '\u{2502}');
    let surmount_dot = mask_at(&img, FIRST_TOON_ROW, '\u{25C9}');
    let zero_o = encode_png_rgb(&dark_line("0O"));
    let zero = cell_mask(&zero_o, 0);
    let o_upper = cell_mask(&zero_o, 1);

    assert_ne!(tilde, tofu, "re-encoded ~ must not be diamond tofu");
    assert_ne!(slash, tofu, "re-encoded slash must not be diamond tofu");
    assert_ne!(bracket, tofu, "re-encoded [ must not be diamond tofu");
    assert_ne!(bar, tofu, "re-encoded box bar must not be diamond tofu");
    assert_ne!(
        surmount_dot, tofu,
        "re-encoded Surmount dot must not be diamond tofu"
    );
    assert_ne!(five, s_upper, "digit 5 must not be S (256K not 2S6K)");
    assert_ne!(zero, o_upper, "digit 0 must not be O");
    assert!(
        ink_row_span(&slash) >= 12,
        "slash must span most of the cell, span={}",
        ink_row_span(&slash)
    );
    assert!(
        ink_count(&h) >= 8,
        "H in HB-13 must keep ink, count={}",
        ink_count(&h)
    );
}

/// O and D must stay distinct so HELLO does not OCR as HELLD.
#[test]
fn screenshot_png_o_and_d_glyphs_are_distinct() {
    let text = "HELLO OD";
    let img = encode_png_rgb(&dark_line(text));
    let o = mask_at(&img, text, 'O');
    let d = mask_at(&img, text, 'D');
    assert_ne!(
        o, d,
        "O and D must be different ink; same 5x7 oval OCR'd HELLO as HELLD"
    );
    assert!(
        ink_count(&o) >= 8 && ink_count(&d) >= 8,
        "O and D must keep real ink, O={} D={}",
        ink_count(&o),
        ink_count(&d)
    );
    let tofu = diamond_tofu_mask();
    let copy = encode_png_rgb(&dark_line("\u{29C9}"));
    let copy_mask = cell_mask(&copy, 0);
    assert_ne!(copy_mask, tofu, "copy-icon chrome must not be diamond tofu");
    assert_ne!(
        copy_mask.first().copied().unwrap_or(0),
        0xFF,
        "copy-icon chrome must not be the hollow unknown-glyph box (full top bar)"
    );
    assert!(
        ink_count(&copy_mask) >= 8,
        "copy-icon chrome must keep ink, count={}",
        ink_count(&copy_mask)
    );
}
