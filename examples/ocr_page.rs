//! Spike: OCR one PNG with the statically linked Tesseract.
//! usage: cargo run --release --example ocr_page -- <image.png> <tessdata-dir> <lang>
use std::{env, error::Error, time::Instant};
use tesseract_rs::{TessPageSegMode, TesseractAPI};

fn main() -> Result<(), Box<dyn Error>> {
    let a: Vec<String> = env::args().collect();
    if a.len() != 4 {
        eprintln!("usage: ocr_page <image.png> <tessdata-dir> <lang>");
        std::process::exit(2);
    }
    let img = image::open(&a[1])?.to_luma8();
    let (w, h) = img.dimensions();
    let api = TesseractAPI::new();
    api.init(&a[2], &a[3])?;
    api.set_page_seg_mode(TessPageSegMode::PSM_AUTO)?;
    let t = Instant::now();
    api.set_image(img.as_raw(), w as i32, h as i32, 1, w as i32)?;
    api.set_source_resolution(300)?;
    let text = api.get_utf8_text()?;
    eprintln!("{}x{} lang={} conf={} secs={:.2}", w, h, a[3], api.mean_text_conf()?, t.elapsed().as_secs_f32());
    print!("{text}");
    Ok(())
}
