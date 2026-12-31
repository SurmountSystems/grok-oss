//! Named OCR accuracy contracts for a dark grok-oss TUI.
//!
//! The saved screenshot fixture is the 2026-12-29 sudax-fallback-live
//! grok-oss 1.0.45 frame (HB-13, 128K, Surmount, just check-remote).
//! The live fixture is the 2026-12-30 sudax-ocr-accuracy-live frame
//! (`HB-13`, `256K`, `tasks 1/1`, `1.0.45`). Ignore-ascii-case is not
//! enough: live OCR was all-caps, `HE-13`, `2S6K`, no slashes, no 0/5.
//! Header+footer paint must OCR `HB-13`, `[L1]`, a percent, and `Grok OSS`
//! (live 2026-12-31 miss: `MB-13`, `[LL]`, `Lo erokoss`).
//! The live post-install 744x768 Fail-OCR PNG (2026-12-31 sudax recapture)
//! must OCR the same tokens. Recipe `garbage=no` is not that contract.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use xai_grok_pager_render::buffer_text::buffer_text;
use xai_grok_pager_render::tui_screenshot::{
    PNG_MAGIC, encode_ratatui_buffer_as_png, ocr_png_bytes_in_memory, ocr_ratatui_buffer_in_memory,
    recase_tui_chrome,
};

/// Copied from `~/.agents/reports/sudax-fallback-live/screen.png`.
const DARK_TUI_HB13_GROK_OSS_SCREEN_PNG: &[u8] =
    include_bytes!("fixtures/dark_tui_hb13_grok_oss_screen.png");

/// Copied from `~/.agents/reports/sudax-ocr-accuracy-live/screen.png`.
const DARK_TUI_HB13_LIVE_SUDAX_OCR_ACCURACY_PNG: &[u8] =
    include_bytes!("fixtures/dark_tui_hb13_live_sudax_ocr_accuracy.png");

/// Copied from `~/.agents/reports/sudax-ocr-post-install-372-370-nonsx/screen.png`.
/// Live post-install 744x768 Fail-OCR frame. sha256
/// `facc5e32a5a71f6eddd87c44eab18ec50871527343532ed5ca388d06d7b5d8a9`.
const DARK_TUI_LIVE_POST_INSTALL_744X768_FAIL_OCR_PNG: &[u8] =
    include_bytes!("fixtures/dark_tui_live_post_install_744x768_fail_ocr.png");

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn assert_recovers_displayed_words(text: &str, source: &str) {
    for needle in ["HB-13", "128K", "Surmount", "just check-remote"] {
        assert!(
            contains_ignore_ascii_case(text, needle),
            "{source} OCR must recover displayed {needle:?}, not nonempty garbage; got {text:?}"
        );
    }
    let has_product = text.contains("Grok OSS")
        || contains_ignore_ascii_case(text, "grok-oss")
        || contains_ignore_ascii_case(text, "grok oss");
    assert!(
        has_product,
        "{source} OCR must recover displayed Grok OSS (recase of grok-oss / GROK OSS); got {text:?}"
    );
}

fn assert_recovers_mixed_case_zero_five_slash(text: &str, source: &str) {
    assert!(
        text.contains("HB-13"),
        "{source} OCR must recover HB-13 (not HE-13); got {text:?}"
    );
    assert!(
        text.contains('0'),
        "{source} OCR must recover digit 0; got {text:?}"
    );
    assert!(
        text.contains('5'),
        "{source} OCR must recover digit 5; got {text:?}"
    );
    assert!(
        text.contains('/'),
        "{source} OCR must recover slash; got {text:?}"
    );
    let has_mixed_case_word = text.contains("tasks")
        || text.contains("limits")
        || text.contains("Surmount")
        || text.contains("surmount")
        || text.contains("grok-oss")
        || text.contains("Grok OSS")
        || text.contains("grok-build");
    assert!(
        has_mixed_case_word,
        "{source} OCR must recover a mixed-case displayed word (tasks, limits, Surmount, surmount, grok-oss, Grok OSS, or grok-build), not all-caps; got {text:?}"
    );
}

/// Dark-themed 8x16-class TUI cells with the same chrome words as the fixture PNG.
fn dark_themed_line(line: &str) -> Buffer {
    let width = u16::try_from(line.chars().count().saturating_add(2)).expect("line width fits u16");
    let area = Rect::new(0, 0, width, 3);
    let mut buf = Buffer::empty(area);
    let style = Style::default()
        .fg(Color::Rgb(220, 220, 220))
        .bg(Color::Rgb(10, 10, 10));
    buf.set_style(area, style);
    buf.set_string(1, 1, line, style);
    buf
}

/// Dark-themed 8x16-class TUI cells with the same chrome words as the fixture PNG.
fn dark_themed_displayed_words_buffer() -> Buffer {
    dark_themed_line("HB-13 grok-oss 128K Surmount just check-remote")
}

const TUI_93_COLS: u16 = 93;

fn pad_tui_row_93(s: &str) -> String {
    let mut out: String = s.chars().take(93).collect();
    while out.chars().count() < 93 {
        out.push(' ');
    }
    out
}

fn dark_style() -> Style {
    Style::default()
        .fg(Color::Rgb(220, 220, 220))
        .bg(Color::Rgb(10, 10, 10))
}

/// 93-col header plus boxed footer, same chrome class as the live 2026-12-31 frame.
fn dark_themed_header_and_footer_buffer() -> Buffer {
    let area = Rect::new(0, 0, TUI_93_COLS, 4);
    let mut buf = Buffer::empty(area);
    let style = dark_style();
    buf.set_style(area, style);
    let header = pad_tui_row_93(
        " HB-13 ~/P/surmount/grok-build      243K / 256K │ limits 1% │ Surmount │ tasks 0/5 │ [L1]",
    );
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
    assert_eq!(header.chars().count(), 93, "header row must be 93 cells");
    assert_eq!(footer.chars().count(), 93, "footer row must be 93 cells");
    buf.set_string(0, 0, &header, style);
    buf.set_string(0, 3, &footer, style);
    buf
}

fn painted_row<'a>(rows: &'a [String], idx: usize) -> &'a str {
    rows.get(idx).map(String::as_str).unwrap_or("")
}

fn assert_ocr_reads_hb13_l1_percent_and_footer(text: &str, source: &str) {
    assert!(
        text.contains("HB-13"),
        "{source} OCR must recover HB-13, not MB-13; got {text:?}"
    );
    assert!(
        !text.contains("MB-13"),
        "{source} OCR must not read HB-13 as MB-13; got {text:?}"
    );
    assert!(
        text.contains("[L1]"),
        "{source} OCR must recover [L1], not [LL]; got {text:?}"
    );
    assert!(
        !text.contains("[LL]"),
        "{source} OCR must not read [L1] as [LL]; got {text:?}"
    );
    assert!(
        text.contains("1%"),
        "{source} OCR must recover the painted percentage 1%, not 15; got {text:?}"
    );
    assert!(
        text.contains("Grok OSS"),
        "{source} OCR must recover Grok OSS, not Lo erokoss; got {text:?}"
    );
    let lower = text.to_ascii_lowercase();
    assert!(
        !lower.contains("lo erokoss"),
        "{source} OCR must not read Grok OSS as Lo erokoss; got {text:?}"
    );
}

fn has_digit_percent_token(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|pair| pair[0].is_ascii_digit() && pair[1] == b'%')
}

/// Live post-install 744x768 Fail-OCR PNG: HB-13, [L1], a percent, Grok OSS.
fn assert_ocr_reads_live_post_install_hb13_l1_percent_and_grok_oss(text: &str, source: &str) {
    assert!(
        text.contains("HB-13"),
        "{source} OCR must recover HB-13, not MB-13; got {text:?}"
    );
    assert!(
        !text.contains("MB-13"),
        "{source} OCR must not read HB-13 as MB-13; got {text:?}"
    );
    assert!(
        text.contains("[L1]"),
        "{source} OCR must recover [L1], not [LL]; got {text:?}"
    );
    assert!(
        !text.contains("[LL]"),
        "{source} OCR must not read [L1] as [LL]; got {text:?}"
    );
    assert!(
        has_digit_percent_token(text),
        "{source} OCR must recover a percentage (digit then %); got {text:?}"
    );
    assert!(
        text.contains("Grok OSS"),
        "{source} OCR must recover Grok OSS, not Co Grokoss or Lo erokoss; got {text:?}"
    );
    assert!(
        !text.contains("Co Grokoss"),
        "{source} OCR must not read Grok OSS as Co Grokoss; got {text:?}"
    );
    let lower = text.to_ascii_lowercase();
    assert!(
        !lower.contains("lo erokoss"),
        "{source} OCR must not read Grok OSS as Lo erokoss; got {text:?}"
    );
}

#[test]
#[serial_test::serial]
fn ocr_saved_dark_tui_png_recovers_hb13_grok_oss_128k_surmount() {
    assert!(
        DARK_TUI_HB13_GROK_OSS_SCREEN_PNG.starts_with(PNG_MAGIC),
        "fixture must be a PNG"
    );
    let img = image::load_from_memory_with_format(
        DARK_TUI_HB13_GROK_OSS_SCREEN_PNG,
        image::ImageFormat::Png,
    )
    .expect("fixture PNG decodes")
    .to_rgb8();
    assert_eq!(
        (img.width(), img.height()),
        (744, 768),
        "fixture must be the 93x48 cell 8x16 grok-oss TUI screenshot"
    );
    let text = ocr_png_bytes_in_memory(DARK_TUI_HB13_GROK_OSS_SCREEN_PNG)
        .expect("OCR of the saved dark TUI PNG");
    assert_recovers_displayed_words(&text, "saved dark TUI PNG");
}

#[test]
#[serial_test::serial]
fn ocr_dark_themed_ratatui_buffer_recovers_displayed_words() {
    let buf = dark_themed_displayed_words_buffer();
    let text = ocr_ratatui_buffer_in_memory(&buf).expect("OCR of a dark-themed ratatui Buffer");
    assert_recovers_displayed_words(&text, "dark-themed ratatui Buffer");
}

#[test]
#[serial_test::serial]
fn ocr_live_png_recovers_mixed_case_hb13_and_digits_0_and_5() {
    assert!(
        DARK_TUI_HB13_LIVE_SUDAX_OCR_ACCURACY_PNG.starts_with(PNG_MAGIC),
        "live fixture must be a PNG"
    );
    let img = image::load_from_memory_with_format(
        DARK_TUI_HB13_LIVE_SUDAX_OCR_ACCURACY_PNG,
        image::ImageFormat::Png,
    )
    .expect("live fixture PNG decodes")
    .to_rgb8();
    assert_eq!(
        (img.width(), img.height()),
        (744, 768),
        "live fixture must be the 93x48 cell 8x16 grok-oss TUI screenshot"
    );
    let text = ocr_png_bytes_in_memory(DARK_TUI_HB13_LIVE_SUDAX_OCR_ACCURACY_PNG)
        .expect("OCR of the live dark TUI PNG");
    println!("ocr_live_png_recovers_mixed_case_hb13_and_digits_0_and_5: {text:?}");
    assert_recovers_mixed_case_zero_five_slash(&text, "live dark TUI PNG");
    assert!(
        text.contains("256K") || text.contains("256k"),
        "live dark TUI PNG OCR must recover 256K with digit 5, not 2S6K; got {text:?}"
    );
}

#[test]
#[serial_test::serial]
fn ocr_dark_buffer_preserves_lowercase_slashes_and_zero_five() {
    let buf = dark_themed_line("HB-13 tasks 0/5 Surmount");
    let text = ocr_ratatui_buffer_in_memory(&buf)
        .expect("OCR of mixed-case Buffer with slashes and digits 0/5");
    println!("ocr_dark_buffer_preserves_lowercase_slashes_and_zero_five: {text:?}");
    assert_recovers_mixed_case_zero_five_slash(&text, "dark-themed mixed-case Buffer");
}

/// Painted 93-col header+footer screenshot must OCR HB-13, [L1], 1%, and Grok OSS.
#[test]
#[serial_test::serial]
fn ocr_dark_tui_reads_hb13_l1_percent_and_footer() {
    let buf = dark_themed_header_and_footer_buffer();
    let painted = buffer_text(&buf);
    let header = painted_row(&painted.rows, 0);
    let footer = painted_row(&painted.rows, 3);
    assert!(
        header.contains("HB-13") && header.contains("[L1]") && header.contains("1%"),
        "header cells must paint HB-13, [L1], and 1%; got {header:?}"
    );
    assert!(
        footer.contains("Grok OSS"),
        "footer cells must paint Grok OSS; got {footer:?}"
    );
    assert!(
        !header.contains("grok-oss") && !footer.contains("grok-oss"),
        "painted chrome must not include grok-oss so OCR cannot cheat on a body URL; header={header:?} footer={footer:?}"
    );

    let png = encode_ratatui_buffer_as_png(&buf).expect("encode painted header+footer PNG");
    assert!(
        png.starts_with(PNG_MAGIC),
        "painted screenshot must be a PNG"
    );
    let from_png = ocr_png_bytes_in_memory(&png).expect("OCR of painted dark TUI screenshot PNG");
    println!("ocr_dark_tui_reads_hb13_l1_percent_and_footer png: {from_png:?}");
    assert_ocr_reads_hb13_l1_percent_and_footer(&from_png, "painted dark TUI screenshot PNG");

    let from_buf =
        ocr_ratatui_buffer_in_memory(&buf).expect("OCR of painted dark TUI header+footer Buffer");
    println!("ocr_dark_tui_reads_hb13_l1_percent_and_footer buf: {from_buf:?}");
    assert_ocr_reads_hb13_l1_percent_and_footer(&from_buf, "painted dark TUI Buffer");
}

/// Saved live post-install 744x768 Fail-OCR PNG must OCR HB-13, [L1], a percent, and Grok OSS.
#[test]
#[serial_test::serial]
fn ocr_live_post_install_744x768_png_reads_hb13_l1_percent_and_grok_oss() {
    assert!(
        DARK_TUI_LIVE_POST_INSTALL_744X768_FAIL_OCR_PNG.starts_with(PNG_MAGIC),
        "live post-install Fail-OCR fixture must be a PNG"
    );
    assert_eq!(
        DARK_TUI_LIVE_POST_INSTALL_744X768_FAIL_OCR_PNG.len(),
        115373,
        "live post-install Fail-OCR fixture must be the 115373-byte sudax recapture"
    );
    let img = image::load_from_memory_with_format(
        DARK_TUI_LIVE_POST_INSTALL_744X768_FAIL_OCR_PNG,
        image::ImageFormat::Png,
    )
    .expect("live post-install Fail-OCR fixture PNG decodes")
    .to_rgb8();
    assert_eq!(
        (img.width(), img.height()),
        (744, 768),
        "live post-install Fail-OCR fixture must be the 93x48 cell 8x16 grok-oss TUI screenshot"
    );
    let text = ocr_png_bytes_in_memory(DARK_TUI_LIVE_POST_INSTALL_744X768_FAIL_OCR_PNG)
        .expect("OCR of the live post-install 744x768 Fail-OCR PNG");
    println!("ocr_live_post_install_744x768_png_reads_hb13_l1_percent_and_grok_oss: {text:?}");
    assert_ocr_reads_live_post_install_hb13_l1_percent_and_grok_oss(
        &text,
        "live post-install 744x768 Fail-OCR PNG",
    );
}

/// Hyphen vs space and case only. Does not rewrite live LSTM soup.
#[test]
fn recase_tui_chrome_hyphen_space_family_not_soup() {
    assert_eq!(recase_tui_chrome("grok-oss"), "Grok OSS");
    assert_eq!(recase_tui_chrome("GROK-OSS"), "Grok OSS");
    assert_eq!(recase_tui_chrome("GROK OSS"), "Grok OSS");
    assert_eq!(recase_tui_chrome("grok oss"), "Grok OSS");
    assert_eq!(recase_tui_chrome("Grok OSS"), "Grok OSS");
    let soup = "HB-13 [LL] Co Grokoss Lo erokoss CS erokoss Grok 066 Grok 0GE";
    let got = recase_tui_chrome(soup);
    assert_eq!(got, soup, "LSTM soup must not recase; got {got:?}");
    assert!(got.contains("Co Grokoss"), "{got:?}");
    assert!(got.contains("[LL]"), "{got:?}");
    assert!(!got.contains("Grok OSS"), "{got:?}");
}
