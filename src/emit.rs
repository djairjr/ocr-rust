//! Output, derived from the record: `txt`, `md`, `json`.

use crate::{clean, record::PageRecord};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Txt,
    Md,
    Json,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Txt => "txt",
            Format::Md => "md",
            Format::Json => "json",
        }
    }
}

/// Cleaned paragraphs per page, running headers and footers removed unless `keep_headers`.
pub fn pages_to_paragraphs(recs: &[&PageRecord], keep_headers: bool) -> Vec<(u32, Vec<String>)> {
    let normalized: Vec<(u32, String)> = recs.iter().map(|r| (r.page, clean::normalize(&r.text))).collect();
    let running = if keep_headers { Vec::new() } else { clean::running_lines(&normalized) };
    normalized
        .iter()
        .map(|(n, t)| (*n, clean::reflow(&clean::strip_running(t, &running))))
        .collect()
}

pub fn render(recs: &[&PageRecord], fmt: Format, keep_headers: bool) -> String {
    let pages = pages_to_paragraphs(recs, keep_headers);
    match fmt {
        Format::Txt => {
            // Pages are separated by a form feed; paragraphs by a blank line.
            let body: Vec<String> = pages.iter().map(|(_, ps)| ps.join("\n\n")).collect();
            body.join("\n\u{c}\n") + "\n"
        }
        Format::Md => {
            // The page anchor is a raw HTML comment: rustranslator leaves HTML untouched, so the
            // anchors survive a translation.
            let mut out = String::new();
            for (n, ps) in &pages {
                out.push_str(&format!("<!-- page {n} -->\n\n"));
                if !ps.is_empty() {
                    out.push_str(&ps.join("\n\n"));
                    out.push_str("\n\n");
                }
            }
            out
        }
        Format::Json => {
            let arr: Vec<_> = recs
                .iter()
                .zip(pages.iter())
                .map(|(r, (_, ps))| {
                    json!({
                        "page": r.page,
                        "source": r.source,
                        "lang": r.lang,
                        "lang_by": r.lang_by,
                        "confidence": r.conf,
                        "flags": r.flags,
                        "text": ps.join("\n\n"),
                    })
                })
                .collect();
            serde_json::to_string_pretty(&arr).unwrap_or_default() + "\n"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(page: u32, text: &str) -> PageRecord {
        PageRecord {
            page,
            source: "text".into(),
            lang: Some("por".into()),
            lang_by: Some("text-layer".into()),
            conf: None,
            flags: vec![],
            secs: 0.0,
            text: text.into(),
        }
    }

    #[test]
    fn md_has_a_page_anchor_and_unwrapped_paragraphs() {
        let a = rec(1, "primeira linha\nsegunda linha");
        let b = rec(2, "outra pagina");
        let md = render(&[&a, &b], Format::Md, true);
        assert!(md.contains("<!-- page 1 -->\n\nprimeira linha segunda linha\n\n"), "{md}");
        assert!(md.contains("<!-- page 2 -->"));
    }

    #[test]
    fn txt_separates_pages_with_a_form_feed() {
        let a = rec(1, "um");
        let b = rec(2, "dois");
        assert_eq!(render(&[&a, &b], Format::Txt, true), "um\n\u{c}\ndois\n");
    }

    #[test]
    fn json_carries_page_source_and_flags() {
        let mut a = rec(7, "texto");
        a.flags.push("low_conf".into());
        let v: serde_json::Value = serde_json::from_str(&render(&[&a], Format::Json, true)).unwrap();
        assert_eq!(v[0]["page"], 7);
        assert_eq!(v[0]["flags"][0], "low_conf");
        assert_eq!(v[0]["source"], "text");
    }
}
