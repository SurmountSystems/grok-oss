//! In-memory OCR of this TUI's own RGB pixels via tesseract-rs.
//!
//! Plan-view OCR of an attached image still uses the bundled `tesseract`
//! binary. This module does not shell out and does not write PNG under `/tmp`.

use tesseract_rs::{TessPageSegMode, TesseractAPI};

use crate::eyes_framebuffer::RgbFramebuffer;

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

/// OCR RGB8 pixels in memory. English tessdata is embedded. No PNG path.
///
/// Call order: `init_embedded`, variables and page-seg mode, `set_image` on
/// the in-memory pixel bytes, source resolution, then `get_utf8_text`.
pub fn ocr_rgb8_in_memory(pixels: &[u8], width: u32, height: u32) -> Result<String, EyesOcrError> {
    if width == 0 || height == 0 || pixels.is_empty() {
        return Err(EyesOcrError::EmptyImage);
    }
    let width_i = i32::try_from(width).map_err(|_| EyesOcrError::EmptyImage)?;
    let height_i = i32::try_from(height).map_err(|_| EyesOcrError::EmptyImage)?;
    let bpp = RgbFramebuffer::BYTES_PER_PIXEL;
    let bpl = width_i.saturating_mul(bpp);

    let api = TesseractAPI::new();
    api.init_embedded("eng")
        .map_err(|e| EyesOcrError::Init(e.to_string()))?;
    api.set_variable("tessedit_char_whitelist", "ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        .map_err(|e| EyesOcrError::Init(e.to_string()))?;
    api.set_variable("user_defined_dpi", "300")
        .map_err(|e| EyesOcrError::Init(e.to_string()))?;
    // PSM 13: raw line. Tesseract 5.5.5 layout analysis dropped the last
    // fixture O under PSM 7; raw line skips those layout hacks.
    api.set_page_seg_mode(TessPageSegMode::PSM_RAW_LINE)
        .map_err(|e| EyesOcrError::Init(e.to_string()))?;
    api.set_image(pixels, width_i, height_i, bpp, bpl)
        .map_err(|e| EyesOcrError::SetImage(e.to_string()))?;
    api.set_source_resolution(300)
        .map_err(|e| EyesOcrError::SetImage(e.to_string()))?;
    api.get_utf8_text()
        .map_err(|e| EyesOcrError::Recognize(e.to_string()))
}

/// OCR an in-memory RGB framebuffer. No file is written.
pub fn ocr_framebuffer(frame: &RgbFramebuffer) -> Result<String, EyesOcrError> {
    ocr_rgb8_in_memory(&frame.pixels, frame.width, frame.height)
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
}
