//! The configuration file: the places and habits a person sets once, instead of repeating them on
//! every command line.
//!
//! Precedence, from the strongest: command-line flag, environment variable, this file, built-in
//! default. There is deliberately **no `lang` key**: a default language is the failure the language
//! chain exists to avoid (see docs/design.md), so the language is never configured, only decided or
//! asked for.
//!
//! The file is `$OCR_RUST_CONFIG`, else `$XDG_CONFIG_HOME/ocr-rust/config.json`, else
//! `~/.config/ocr-rust/config.json`. A missing file is normal; a file that does not parse is an
//! error, never silently ignored, and so is a key the program does not know (a misspelt key that
//! quietly does nothing is worse than a refusal).

use crate::emit::Format;
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Directory with the `*.traineddata` files.
    pub tessdata: Option<PathBuf>,
    /// Directory with the `best` models, for the second reading of low-confidence pages.
    pub tessdata_best: Option<PathBuf>,
    /// Path of `libpdfium.so`.
    pub pdfium: Option<PathBuf>,
    /// Where records and outputs go.
    pub output_dir: Option<PathBuf>,
    /// `txt`, `md` or `json`.
    pub format: Option<String>,
    /// OCR workers.
    pub jobs: Option<usize>,
    /// Keep running headers and footers in the output.
    pub keep_headers: Option<bool>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Config = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if c.jobs == Some(0) {
            return Err("`jobs` must be at least 1".into());
        }
        if let Some(f) = &c.format {
            c.format_value().map_err(|_| format!("`format` is `{f}`: use txt, md or json"))?;
        }
        Ok(c)
    }

    pub fn format_value(&self) -> Result<Option<Format>, ()> {
        match self.format.as_deref() {
            None => Ok(None),
            Some("txt") => Ok(Some(Format::Txt)),
            Some("md") => Ok(Some(Format::Md)),
            Some("json") => Ok(Some(Format::Json)),
            Some(_) => Err(()),
        }
    }
}

pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OCR_RUST_CONFIG") {
        return Some(PathBuf::from(p));
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
        return Some(Path::new(&x).join("ocr-rust/config.json"));
    }
    std::env::var_os("HOME").map(|h| Path::new(&h).join(".config/ocr-rust/config.json"))
}

fn read() -> Result<Config, String> {
    let Some(p) = path() else { return Ok(Config::default()) };
    match std::fs::read_to_string(&p) {
        Ok(text) => Config::parse(&text).map_err(|e| format!("{}: {e}", p.display())),
        // Only "no such file" is normal. A file that exists and cannot be read is a problem.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

static CONFIG: OnceLock<Result<Config, String>> = OnceLock::new();

/// The configuration, read once per process.
pub fn get() -> Result<&'static Config, String> {
    CONFIG.get_or_init(read).as_ref().map_err(Clone::clone)
}

/// For the places that only want a value if there is one: an error was already reported by the
/// entry point (`main`, `mcp::serve`), which calls `get` first.
pub fn current() -> Option<&'static Config> {
    get().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_file_parses() {
        let c = Config::parse(
            r#"{"tessdata":"/d","tessdata_best":"/b","pdfium":"/p.so","output_dir":"/o","format":"md","jobs":4,"keep_headers":true}"#,
        )
        .unwrap();
        assert_eq!(c.jobs, Some(4));
        assert_eq!(c.format_value(), Ok(Some(Format::Md)));
    }

    #[test]
    fn an_empty_object_is_a_valid_file() {
        assert_eq!(Config::parse("{}").unwrap(), Config::default());
    }

    #[test]
    fn there_is_no_default_language_key() {
        assert!(Config::parse(r#"{"lang":"por"}"#).is_err());
    }

    #[test]
    fn an_unknown_key_a_bad_format_and_zero_jobs_are_refused() {
        assert!(Config::parse(r#"{"tessdta":"/d"}"#).is_err());
        assert!(Config::parse(r#"{"format":"pdf"}"#).is_err());
        assert!(Config::parse(r#"{"jobs":0}"#).is_err());
        assert!(Config::parse("not json").is_err());
    }
}
