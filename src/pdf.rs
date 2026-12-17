//! PDFium behind a small surface: page count, text layer, a gray render.
//! The library is loaded at run time (see docs/design.md, "PDFium").

use pdfium_render::prelude::*;
use std::path::Path;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Pdf {
    doc: PdfDocument<'static>,
}

impl Pdf {
    pub fn open(lib: &Path, file: &Path) -> Result<Self> {
        let bindings = Pdfium::bind_to_library(lib)
            .map_err(|e| format!("cannot load PDFium from {}: {e}", lib.display()))?;
        // The library must outlive every document and page; a command-line run owns the process,
        // so it is given the process's lifetime instead of threading a lifetime through the code.
        let pdfium: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
        let doc = pdfium
            .load_pdf_from_file(file, None)
            .map_err(|e| format!("cannot open {}: {e}", file.display()))?;
        Ok(Self { doc })
    }

    pub fn page_count(&self) -> u32 {
        self.doc.pages().len() as u32
    }

    /// The text layer of page `n` (1-based), empty when there is none.
    pub fn text(&self, n: u32) -> String {
        self.doc
            .pages()
            .get((n - 1) as PdfPageIndex)
            .ok()
            .and_then(|p| p.text().ok().map(|t| t.all()))
            .unwrap_or_default()
    }

    /// Page `n` (1-based) as 8-bit gray at `dpi`: `(pixels, width, height)`.
    pub fn render_gray(&self, n: u32, dpi: f32) -> Result<(Vec<u8>, u32, u32)> {
        let page = self.doc.pages().get((n - 1) as PdfPageIndex)?;
        let cfg = PdfRenderConfig::new().scale_page_by_factor(dpi / 72.0);
        let img = page.render_with_config(&cfg)?.as_image()?.into_luma8();
        let (w, h) = img.dimensions();
        Ok((img.into_raw(), w, h))
    }
}
