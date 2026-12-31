#![deny(clippy::indexing_slicing)]

pub mod eyes_framebuffer;
pub mod eyes_tesseract;

pub use eyes_framebuffer::{
    CELL_PX_H, CELL_PX_W, EyesFramebufferError, FIXTURE_OCR_TEXT, PNG_MAGIC, RgbFramebuffer,
    decode_png_to_rgb, encode_framebuffer_png, encode_rgb8_png, fill_rect, hello_fixture_rgb,
    paint_glyph_scaled, put_pixel,
};
pub use eyes_tesseract::{
    EyesOcrError, TESSERACT_CHAR_WHITELIST, normalize_native_8x16_ocr_cells, ocr_framebuffer,
    ocr_many_framebuffers, ocr_rgb8_in_memory,
};
