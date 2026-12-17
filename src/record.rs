//! The record: one JSON line per page, appended and flushed as the work happens. It is the source
//! of truth; every output file is derived from it, and it is what makes a run resumable.
//! The keys are English and are a format, not a message: they never follow the locale.

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageRecord {
    pub page: u32,
    /// `text` (the PDF's own text layer) or `ocr`.
    pub source: String,
    pub lang: Option<String>,
    /// Which step of the language chain decided: `user`, `text-layer`, `metadata`, `ocr-sample`, `record` (a retry).
    pub lang_by: Option<String>,
    /// Mean confidence of the OCR, 0–100. `None` for the text layer.
    pub conf: Option<i32>,
    /// Why a person should look: `low_conf`, `text_layer_rejected:<why>`, `ocr_junk:<why>`,
    /// `retried_best`, `retried`, `empty`.
    pub flags: Vec<String>,
    pub secs: f32,
    pub text: String,
}

impl PageRecord {
    /// Flags that mean "a person should read this page". `empty` (a blank page is normal), `retried_best` and `text_layer_rejected`
    /// are information: the page was handled, and the record says how.
    pub fn needs_person(&self) -> bool {
        self.flags.iter().any(|f| f == "low_conf" || f.starts_with("ocr_junk"))
    }
}

pub struct Registry {
    path: PathBuf,
    file: File,
    pub done: BTreeMap<u32, PageRecord>,
}

/// Reads a record without opening it for writing. A line cut off by a crash is ignored.
pub fn load(path: &Path) -> std::io::Result<BTreeMap<u32, PageRecord>> {
    let mut done = BTreeMap::new();
    for line in BufReader::new(File::open(path)?).lines() {
        if let Ok(rec) = serde_json::from_str::<PageRecord>(&line?) {
            done.insert(rec.page, rec);
        }
    }
    Ok(done)
}

impl Registry {
    /// Opens the record, keeping what is already there unless `fresh`. A last line cut off by a
    /// crash is ignored; the page it held is simply done again.
    pub fn open(path: &Path, fresh: bool) -> std::io::Result<Self> {
        let done = if !fresh && path.exists() { load(path)? } else { BTreeMap::new() };
        let file = if fresh {
            File::create(path)?
        } else {
            OpenOptions::new().create(true).append(true).open(path)?
        };
        Ok(Self { path: path.to_path_buf(), file, done })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends and flushes at once: a process that dies holds its work and its evidence in the
    /// same place.
    pub fn append(&mut self, rec: PageRecord) -> std::io::Result<()> {
        let mut line = serde_json::to_string(&rec).map_err(std::io::Error::other)?;
        line.push('\n');
        self.file.write_all(line.as_bytes())?;
        self.file.flush()?;
        self.done.insert(rec.page, rec);
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct Task {
    pub input: String,
    pub pages: u32,
    /// `running`, `finished`, `cancelled`, `needs_lang`.
    pub state: String,
    pub recorded: usize,
    pub flagged: Vec<u32>,
    pub lang: Option<String>,
    /// Present when `state` is `needs_lang`: what each step of the language chain found.
    pub diagnosis: Option<String>,
}

impl Task {
    pub fn read(path: &Path) -> std::io::Result<Self> {
        serde_json::from_slice(&std::fs::read(path)?).map_err(std::io::Error::other)
    }

    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, serde_json::to_string_pretty(self).map_err(std::io::Error::other)? + "\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(page: u32) -> PageRecord {
        PageRecord {
            page,
            source: "ocr".into(),
            lang: Some("por".into()),
            lang_by: Some("user".into()),
            conf: Some(94),
            flags: vec![],
            secs: 0.5,
            text: format!("texto {page}"),
        }
    }

    #[test]
    fn append_then_reopen_resumes() {
        let dir = std::env::temp_dir().join(format!("ocr-rust-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.pages.jsonl");
        {
            let mut r = Registry::open(&p, true).unwrap();
            r.append(rec(1)).unwrap();
            r.append(rec(2)).unwrap();
        }
        let r = Registry::open(&p, false).unwrap();
        assert_eq!(r.done.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
        let r = Registry::open(&p, true).unwrap();
        assert!(r.done.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_truncated_last_line_is_ignored() {
        let dir = std::env::temp_dir().join(format!("ocr-rust-test-trunc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("b.pages.jsonl");
        let good = serde_json::to_string(&rec(1)).unwrap();
        std::fs::write(&p, format!("{good}\n{{\"page\":2,\"sour")).unwrap();
        let r = Registry::open(&p, false).unwrap();
        assert_eq!(r.done.len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }
}
