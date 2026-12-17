//! Spike: for every page of a PDF, report the text-layer size; optionally render one page
//! and OCR it.
//! usage: pdf_probe <libpdfium.so> <file.pdf> [<tessdata-dir> <lang> <page-number>]
use pdfium_render::prelude::*;
use std::{env, error::Error, time::Instant};
use tesseract_rs::{TessPageSegMode, TesseractAPI};

fn main() -> Result<(), Box<dyn Error>> {
    let a: Vec<String> = env::args().collect();
    if a.len() != 3 && a.len() != 6 {
        eprintln!("usage: pdf_probe <libpdfium.so> <file.pdf> [<tessdata-dir> <lang> <page>]");
        std::process::exit(2);
    }
    let pdfium = Pdfium::new(Pdfium::bind_to_library(&a[1])?);
    let doc = pdfium.load_pdf_from_file(&a[2], None)?;
    let pages = doc.pages();
    let n = pages.len();

    // Text layer census: characters per page, whitespace excluded.
    let t = Instant::now();
    let mut with_text = 0usize;
    let mut sample = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let chars = page
            .text()
            .map(|t| t.all().chars().filter(|c| !c.is_whitespace()).count())
            .unwrap_or(0);
        if chars >= 50 {
            with_text += 1;
        }
        if i % (n as usize / 8).max(1) == 0 {
            sample.push(format!("p{}={}", i + 1, chars));
        }
    }
    println!(
        "{n} pages, {with_text} with text layer (>=50 chars), census {:.2}s; sample: {}",
        t.elapsed().as_secs_f32(),
        sample.join(" ")
    );

    if a.len() == 6 {
        let page_no: u16 = a[5].parse()?;
        let page = pages.get((page_no - 1) as PdfPageIndex)?;
        let t = Instant::now();
        // 300 dpi: PDF points are 1/72 inch.
        let cfg = PdfRenderConfig::new().scale_page_by_factor(300.0 / 72.0);
        let img = page.render_with_config(&cfg)?.as_image()?.into_luma8();
        let (w, h) = img.dimensions();
        let render = t.elapsed().as_secs_f32();

        let api = TesseractAPI::new();
        api.init(&a[3], &a[4])?;
        api.set_page_seg_mode(TessPageSegMode::PSM_AUTO)?;
        let t = Instant::now();
        api.set_image(img.as_raw(), w as i32, h as i32, 1, w as i32)?;
        api.set_source_resolution(300)?;
        let text = api.get_utf8_text()?;
        eprintln!(
            "page {page_no}: {w}x{h}, render {render:.2}s, ocr {:.2}s, conf {}, {} chars",
            t.elapsed().as_secs_f32(),
            api.mean_text_conf()?,
            text.chars().count()
        );
        print!("{text}");
    }
    Ok(())
}
