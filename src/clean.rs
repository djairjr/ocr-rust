//! Turning what a page holds into prose: PDFium returns one text line per line of the page and
//! Tesseract returns paragraphs separated by blank lines. For `md` and `txt` both must become
//! paragraphs of unwrapped lines (rustranslator translates per paragraph and a half sentence
//! per line ruins it). The record keeps the raw text; this runs when emitting.

use std::collections::HashMap;

/// PDFium marks a line-end hyphen it generated with U+0002; make it an ordinary hyphen.
pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{2}', "-")
        .replace('\u{feff}', "")
        .replace('\u{fffe}', "")
        .replace('\u{c}', "\n\n")
}

fn ends_sentence(line: &str) -> bool {
    line.trim_end().ends_with(['.', '!', '?', ':', '"', '”', ')', '»', ';'])
}

/// Joins `con-` + `siderados` into `considerados` when the next line continues in lower case.
/// A true compound broken at its hyphen (`guarda-` / `chuva`) loses the hyphen; the raw text in the
/// record still has it.
fn join_lines(prev: &mut String, next: &str) {
    let hyphenated = prev.ends_with('-')
        && prev.chars().rev().nth(1).is_some_and(|c| c.is_alphabetic())
        && next.chars().next().is_some_and(|c| c.is_lowercase());
    if hyphenated {
        prev.pop();
    } else {
        prev.push(' ');
    }
    prev.push_str(next);
}

/// Lines to paragraphs. A blank line is always a break. Without blank lines (PDFium) a line that
/// is clearly shorter than its neighbours and ends a sentence also ends the paragraph.
pub fn reflow(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut lens: Vec<usize> = lines.iter().filter(|l| !l.is_empty()).map(|l| l.chars().count()).collect();
    lens.sort_unstable();
    // The upper quartile stands for "a full line", robust against a few very short ones.
    let full = lens.get(lens.len() * 3 / 4).copied().unwrap_or(0);

    let mut paras: Vec<String> = Vec::new();
    let mut cur = String::new();
    for l in &lines {
        if l.is_empty() {
            if !cur.is_empty() {
                paras.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if cur.is_empty() {
            cur.push_str(l);
        } else {
            join_lines(&mut cur, l);
        }
        let short = full > 0 && l.chars().count() * 10 < full * 6;
        if short && ends_sentence(l) {
            paras.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        paras.push(cur);
    }
    paras
}

fn key(line: &str) -> String {
    line.trim()
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c.to_ascii_lowercase() })
        .collect()
}

/// Running headers and footers: lines that open or close at least 40 % of the pages (at least 3),
/// compared with the digits blanked so that page numbers do not hide them.
pub fn running_lines(pages: &[(u32, String)]) -> Vec<String> {
    let counted: Vec<&(u32, String)> = pages.iter().filter(|(_, t)| !t.trim().is_empty()).collect();
    if counted.len() < 3 {
        return Vec::new();
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (_, t) in &counted {
        let ls: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let mut edge: Vec<&str> = ls.iter().take(2).copied().collect();
        edge.extend(ls.iter().rev().take(2).copied());
        edge.sort_unstable();
        edge.dedup();
        for l in edge {
            *seen.entry(key(l)).or_default() += 1;
        }
    }
    let need = (counted.len() * 4).div_ceil(10).max(3);
    seen.into_iter().filter(|(k, n)| *n >= need && k.chars().count() >= 3).map(|(k, _)| k).collect()
}

pub fn strip_running(text: &str, running: &[String]) -> String {
    if running.is_empty() {
        return text.to_string();
    }
    let ls: Vec<&str> = text.lines().collect();
    let non_empty: Vec<usize> = (0..ls.len()).filter(|i| !ls[*i].trim().is_empty()).collect();
    let edge: Vec<usize> = non_empty.iter().take(2).chain(non_empty.iter().rev().take(2)).copied().collect();
    ls.iter()
        .enumerate()
        .filter(|(i, l)| !(edge.contains(i) && running.contains(&key(l))))
        .map(|(_, l)| *l)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyphenated_word_is_joined() {
        let p = reflow("o estigma associado às doenças mentais na so-\nciedade brasileira é grande.");
        assert_eq!(p, vec!["o estigma associado às doenças mentais na sociedade brasileira é grande."]);
    }

    #[test]
    fn hyphen_before_uppercase_or_digit_is_kept() {
        let p = reflow("Lei n. 10.259, de 2001 - \nDecreto");
        assert_eq!(p.len(), 1);
        let q = reflow("pós-\nGraduação");
        assert_eq!(q, vec!["pós- Graduação"]);
    }

    #[test]
    fn blank_line_is_a_paragraph_break() {
        let p = reflow("primeira linha\nsegunda linha\n\nnova ideia aqui\ncontinua");
        assert_eq!(p, vec!["primeira linha segunda linha", "nova ideia aqui continua"]);
    }

    #[test]
    fn short_sentence_ending_line_breaks_without_blank_lines() {
        // PDFium style: no blank lines, the last line of a paragraph is short.
        let t = "uma linha cheia de texto que vai quase até a margem direita da pagina inteira\n\
                 outra linha cheia de texto que vai quase até a margem direita da pagina toda\n\
                 fim curto.\n\
                 uma linha cheia de texto que vai quase até a margem direita da pagina outra\n\
                 e mais uma linha cheia de texto que vai quase até a margem direita da pagina";
        let p = reflow(t);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].ends_with("fim curto."));
    }

    #[test]
    fn pdfium_generated_hyphen_is_normalized() {
        assert_eq!(normalize("con\u{2}\nsiderados"), "con-\nsiderados");
    }

    #[test]
    fn running_headers_and_footers_are_found_and_removed() {
        let words = ["alfa", "beta", "gama", "delta", "epsilon", "zeta"];
        let pages: Vec<(u32, String)> = (1..=6u32)
            .map(|n| {
                let w = words[(n - 1) as usize];
                (n, format!(
                    "DOUTRINA NACIONAL {}\nprimeira linha sobre {w}\nsegunda linha sobre {w}\nterceira linha sobre {w}\nquarta linha sobre {w}\nRevista X, v. 59, p. {}",
                    140 + n, 10 + n))
            })
            .collect();
        let running = running_lines(&pages);
        let out = strip_running(&pages[2].1, &running);
        assert!(!out.contains("DOUTRINA"), "{out}");
        assert!(!out.contains("Revista"), "{out}");
        assert!(out.contains("primeira linha sobre gama"), "{out}");
        assert!(out.contains("quarta linha sobre gama"), "{out}");
    }

    #[test]
    fn nothing_is_stripped_from_short_documents() {
        let pages = vec![(1, "A\nB".to_string()), (2, "A\nB".to_string())];
        assert!(running_lines(&pages).is_empty());
    }
}
