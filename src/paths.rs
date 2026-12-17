//! Where the two external pieces live. Same shape as yt-transcribe's model directory: a flag, then
//! an environment variable, then the places a package or a user would put it.

use std::path::{Path, PathBuf};

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The places looked at, in order, so an error can list them.
pub fn pdfium_candidates(flag: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = flag {
        v.push(p.to_path_buf());
    }
    if let Some(p) = std::env::var_os("OCR_RUST_PDFIUM") {
        v.push(PathBuf::from(p));
    }
    if let Some(p) = crate::config::current().and_then(|c| c.pdfium.clone()) {
        v.push(p);
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.push(dir.join("libpdfium.so"));
    }
    v.push(PathBuf::from("/usr/lib/ocr-rust/libpdfium.so"));
    if let Some(h) = home() {
        v.push(h.join(".local/share/ocr-rust/libpdfium.so"));
    }
    v
}

pub fn find_pdfium(flag: Option<&Path>) -> Result<PathBuf, String> {
    let c = pdfium_candidates(flag);
    c.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
        format!(
            "libpdfium.so not found; looked in:\n  {}\n(run scripts/fetch-pdfium.sh, or pass --pdfium)",
            c.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n  ")
        )
    })
}

pub fn tessdata_candidates(flag: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = flag {
        v.push(p.to_path_buf());
    }
    if let Some(p) = std::env::var_os("OCR_RUST_TESSDATA") {
        v.push(PathBuf::from(p));
    }
    if let Some(p) = crate::config::current().and_then(|c| c.tessdata.clone()) {
        v.push(p);
    }
    if let Some(h) = home() {
        v.push(h.join(".local/share/ocr-rust/tessdata"));
    }
    v.push(PathBuf::from("/usr/share/tesseract-ocr/5/tessdata"));
    v.push(PathBuf::from("/usr/share/tessdata"));
    v
}

/// The first directory that has any `*.traineddata`.
pub fn find_tessdata(flag: Option<&Path>) -> Result<PathBuf, String> {
    let c = tessdata_candidates(flag);
    let has_data = |d: &Path| {
        std::fs::read_dir(d)
            .map(|r| r.flatten().any(|e| e.path().extension().is_some_and(|x| x == "traineddata")))
            .unwrap_or(false)
    };
    c.iter().find(|p| has_data(p)).cloned().ok_or_else(|| {
        format!(
            "no language data (*.traineddata) found; looked in:\n  {}\n(install tesseract-ocr-<lang>, or pass --tessdata)",
            c.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n  ")
        )
    })
}
