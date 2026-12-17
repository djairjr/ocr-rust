//! Tesseract behind a small surface: one engine per (tessdata directory, language).

use crate::pdf::Result;
use std::path::Path;
use tesseract_rs::{TessPageSegMode, TesseractAPI};

pub struct Engine {
    api: TesseractAPI,
}

impl Engine {
    pub fn new(tessdata: &Path, lang: &str) -> Result<Self> {
        // Script models (`Latin`) live in a `script/` subdirectory in the upstream layout; Tesseract
        // takes `script/Latin` as the language name there.
        let mut file = tessdata.join(format!("{lang}.traineddata"));
        let mut lang = lang.to_string();
        let scripted = tessdata.join("script").join(format!("{lang}.traineddata"));
        if !file.is_file() && scripted.is_file() {
            file = scripted;
            lang = format!("script/{lang}");
        }
        let lang = lang.as_str();
        if !file.is_file() {
            // Debian names the script models tesseract-ocr-script-<name>, the languages tesseract-ocr-<code>.
            let package = match lang {
                "Latin" => "tesseract-ocr-script-latn".to_string(),
                other => format!("tesseract-ocr-{}", other.replace('_', "-")),
            };
            return Err(format!(
                "language data for `{lang}` not found: {} (install {package}, or pass --tessdata)",
                file.display()
            )
            .into());
        }
        let api = TesseractAPI::new();
        api.init(tessdata, lang)?;
        // Explicit: the crate's default is not the command line's, and the difference is a junk
        // first line and 5–10 points of confidence (measured).
        api.set_page_seg_mode(TessPageSegMode::PSM_AUTO)?;
        Ok(Self { api })
    }

    /// Reads one 8-bit gray page rendered at 300 dpi: `(text, mean confidence 0–100)`.
    pub fn read(&self, gray: &[u8], w: u32, h: u32) -> Result<(String, i32)> {
        self.api.set_image(gray, w as i32, h as i32, 1, w as i32)?;
        // After set_image, or Tesseract warns and ignores it.
        self.api.set_source_resolution(300)?;
        let text = self.api.get_utf8_text()?;
        let conf = self.api.mean_text_conf()?;
        Ok((text, conf))
    }
}
