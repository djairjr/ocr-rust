//! Is this text real text? A text layer that is present is not necessarily usable: an old OCR pass,
//! a broken font encoding or letter-spaced typography all yield a layer of the right *length*
//! and the wrong *content*. The length check alone (the first version) lets those through.
//!
//! The checks are language-independent on purpose (no dictionary): they look for the
//! fingerprints of broken extraction, not for misspellings.

/// Fewer non-whitespace characters than this: there is no text layer worth the name.
pub const MIN_CHARS: usize = 50;
/// Share of scattered junk characters (replacement, private use, control) above which the layer is
/// rejected. Measured on 27 real PDFs: a mathematics book has 2–9.5 % of its glyphs in the private
/// use area (symbols with no Unicode mapping) around perfectly good prose; text with a broken font
/// map is far above this.
const MAX_JUNK: f32 = 0.12;
/// A run of this many identical junk characters is a dot leader (a table of contents line) that the
/// font map turned into replacement characters. It carries no text and is not counted as junk.
const LEADER_RUN: usize = 3;
/// A run of this many one-letter tokens in a row is letter-spaced typography ("R U S T").
const SPACED_RUN: usize = 3;
/// Vowels / letters of natural Latin-script prose lies well inside this band (pt 0.46, en 0.38,
/// de 0.36, fi 0.45). Consonant soup and number soup fall outside it.
const VOWEL_BAND: (f32, f32) = (0.22, 0.65);
/// Share of the tokens that sit inside letter-spaced runs above which the text is letter-spaced.
/// Counting runs rather than single letters is what keeps tables of variables (`a, c  3, 3`) out.
const MAX_SPACED: f32 = 0.35;
/// The vowel and letter-spacing checks need this many tokens to mean anything.
const MIN_WORDS: usize = 30;

#[derive(Debug, Clone, PartialEq)]
pub struct Quality {
    /// Non-whitespace characters.
    pub chars: usize,
    pub junk: f32,
    pub vowel: Option<f32>,
    pub spaced: Option<f32>,
    /// `None` when the text is usable; otherwise why not.
    pub reason: Option<&'static str>,
}

impl Quality {
    pub fn ok(&self) -> bool {
        self.reason.is_none()
    }
}

fn is_junk(c: char) -> bool {
    c == '\u{FFFD}'
        || ('\u{E000}'..='\u{F8FF}').contains(&c)          // private use: unmapped glyphs
        || ('\u{FFF0}'..='\u{FFFF}').contains(&c)          // specials
        || (c.is_control() && !c.is_whitespace())
}

fn is_vowel(c: char) -> bool {
    matches!(
        c.to_lowercase().next().unwrap_or(c),
        'a' | 'e' | 'i' | 'o' | 'u' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'â' | 'ê' | 'ô' | 'ã' | 'õ' | 'à' | 'è' | 'ì' | 'ò'
            | 'ù' | 'ä' | 'ë' | 'ï' | 'ö' | 'ü' | 'å' | 'æ' | 'œ'
    )
}

/// A letter of the Latin script (Basic Latin through Latin Extended-B).
fn is_latin_letter(c: char) -> bool {
    c.is_alphabetic() && c <= '\u{024F}'
}

/// The text with the junk taken out, and what was taken out.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub text: String,
    /// Scattered junk characters dropped (symbols the PDF has no Unicode for).
    pub dropped: usize,
    /// Runs of repeated junk collapsed to a space (dot leaders).
    pub leaders: usize,
}

/// Cleans what extraction leaves behind: the symbol-font bullet becomes a bullet, runs of one junk
/// character (leaders) become a space, and the remaining junk characters are removed.
pub fn prepare(raw: &str) -> Prepared {
    let cs: Vec<char> = raw.chars().collect();
    let mut text = String::with_capacity(raw.len());
    let (mut dropped, mut leaders) = (0, 0);
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c == '\u{F0B7}' {
            text.push('•');
        } else if is_junk(c) {
            let run = cs[i..].iter().take_while(|x| **x == c).count();
            if run >= LEADER_RUN {
                text.push(' ');
                leaders += 1;
                i += run;
                continue;
            }
            dropped += 1;
        } else {
            text.push(c);
        }
        i += 1;
    }
    Prepared { text, dropped, leaders }
}

pub fn assess(text: &str) -> Quality {
    assess_prepared(&prepare(text))
}

pub fn assess_prepared(p: &Prepared) -> Quality {
    let text = p.text.as_str();
    let chars = text.chars().filter(|c| !c.is_whitespace()).count();
    let mut q = Quality { chars, junk: 0.0, vowel: None, spaced: None, reason: None };
    if chars < MIN_CHARS {
        q.reason = Some("short");
        return q;
    }

    q.junk = p.dropped as f32 / (chars + p.dropped) as f32;
    if q.junk > MAX_JUNK {
        q.reason = Some("junk_chars");
        return q;
    }

    // Tokens as the page shows them; "words" are those made only of letters.
    let tokens: Vec<&str> = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect();
    let words: Vec<&str> = tokens.iter().copied().filter(|w| w.chars().all(|c| c.is_alphabetic())).collect();
    if tokens.len() < MIN_WORDS {
        return q;
    }

    // Letter-spaced typography: long runs of one-letter tokens in a row, made of different letters.
    // A table of marks (`x x x x`) is a run too, of one letter, and is not typography.
    let single = |w: &&str| w.chars().count() == 1 && w.chars().all(|c| c.is_alphabetic());
    let counts = |run: &[&str]| {
        let mut distinct: Vec<char> = run.iter().filter_map(|w| w.chars().next()).flat_map(|c| c.to_lowercase()).collect();
        distinct.sort_unstable();
        distinct.dedup();
        if run.len() >= SPACED_RUN && distinct.len() >= SPACED_RUN { run.len() } else { 0 }
    };
    let (mut in_runs, mut start) = (0usize, 0usize);
    for i in 0..=tokens.len() {
        if i < tokens.len() && single(&tokens[i]) {
            continue;
        }
        in_runs += counts(&tokens[start..i]);
        start = i + 1;
    }
    let spaced = in_runs as f32 / tokens.len() as f32;
    q.spaced = Some(spaced);
    if spaced > MAX_SPACED {
        q.reason = Some("letter_spaced");
        return q;
    }

    // The vowel band is a property of Latin-script prose, measured on real words (3+ letters); a
    // table of variables has too few of them to say anything, and Greek or Cyrillic would fail it
    // unfairly.
    let real: Vec<&str> = words.iter().copied().filter(|w| w.chars().count() >= 3).collect();
    if real.len() >= MIN_WORDS {
        let letters: Vec<char> = real.iter().flat_map(|w| w.chars()).collect();
        let latin = letters.iter().filter(|c| is_latin_letter(**c)).count();
        if latin * 10 >= letters.len() * 8 && latin > 0 {
            let vowels = letters.iter().filter(|c| is_vowel(**c)).count();
            let ratio = vowels as f32 / latin as f32;
            q.vowel = Some(ratio);
            if ratio < VOWEL_BAND.0 || ratio > VOWEL_BAND.1 {
                q.reason = Some("vowel_ratio");
            }
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    const PT: &str = "A discriminação, em âmbito infraconstitucional, seguindo as lições de Celso Antônio \
        Bandeira de Mello, será válida sempre que forem superados três estágios fundamentais, quais sejam: \
        escolha ponderada do fator de discriminação; existência de correlação lógica entre o fator de \
        discriminação e a desequiparação pretendida; e consonância da discriminação com os interesses \
        protegidos pela Constituição.";
    const EN: &str = "The principle of equality does not forbid, in an absolute way, a different legal treatment \
        between certain persons; it only demands that there exist reasonable and fair criteria for such \
        unequal treatment, as the doctrine has repeatedly argued over the last several decades of scholarship.";

    #[test]
    fn prose_passes() {
        assert!(assess(PT).ok(), "{:?}", assess(PT));
        assert!(assess(EN).ok(), "{:?}", assess(EN));
    }

    #[test]
    fn short_text_is_not_a_layer() {
        assert_eq!(assess("23").reason, Some("short"));
        assert_eq!(assess("").reason, Some("short"));
    }

    #[test]
    fn replacement_and_private_use_characters_are_rejected() {
        let bad: String = PT.chars().enumerate().map(|(i, c)| if i % 5 == 0 { '\u{FFFD}' } else { c }).collect();
        assert_eq!(assess(&bad).reason, Some("junk_chars"));
        let pua: String = PT.chars().enumerate().map(|(i, c)| if i % 6 == 0 { '\u{F0A1}' } else { c }).collect();
        assert_eq!(assess(&pua).reason, Some("junk_chars"));
    }

    #[test]
    fn a_few_unmapped_symbols_do_not_condemn_good_prose() {
        // Mathematics: a symbol every ~35 characters has no Unicode value and comes out in the PUA.
        let math: String = PT.chars().enumerate().map(|(i, c)| if i % 35 == 0 { '\u{F0A1}' } else { c }).collect();
        let q = assess(&math);
        assert!(q.ok(), "{q:?}");
        assert!(prepare(&math).dropped > 0);
    }

    #[test]
    fn dot_leaders_turned_into_replacement_characters_are_collapsed() {
        let toc = format!("Sobre o autor{}ix\nIntrodução ao curso{}1\n", "\u{FFFD}".repeat(60), "\u{FFFD}".repeat(70)).repeat(6);
        let p = prepare(&toc);
        assert_eq!(p.dropped, 0);
        assert_eq!(p.leaders, 12);
        assert!(!p.text.contains('\u{FFFD}'));
        assert!(assess(&toc).ok(), "{:?}", assess(&toc));
    }

    #[test]
    fn the_symbol_font_bullet_becomes_a_bullet() {
        assert_eq!(prepare("\u{F0B7} Range: 20-90%").text, "• Range: 20-90%");
    }

    #[test]
    fn tables_of_variables_are_not_letter_spaced() {
        let table = "a, c    3, 3   (l) 3, 3    5, 4 (c)   (l) 5, 4 (c)\nb, d    2, 6 (c)   2, 2   2, 6 (c)   2, 2\n(S; M; D)   Job:0 { 0.0; 1; 10 } { 13.0; 2; 10 }\n".repeat(5);
        assert!(assess(&table).ok(), "{:?}", assess(&table));
    }

    #[test]
    fn a_table_of_marks_is_not_letter_spaced() {
        let marks = "Adjacent 4/9      x     x     x     x\n5/9      x     x     x     x     x     x\nAdjacent 5/9   x   x   x   x   x   x   x\n".repeat(6);
        assert!(assess(&marks).ok(), "{:?}", assess(&marks));
    }

    #[test]
    fn letter_spaced_text_is_rejected() {
        let spaced: String = PT.chars().flat_map(|c| [c, ' ']).collect();
        assert_eq!(assess(&spaced).reason, Some("letter_spaced"));
    }

    #[test]
    fn consonant_soup_is_rejected() {
        // What a broken font map often produces: letters shifted into a consonant-heavy range.
        let soup = "xqz prst bcdfg klmnp vwxzt ".repeat(12);
        assert_eq!(assess(&soup).reason, Some("vowel_ratio"));
    }

    #[test]
    fn shifted_encoding_is_rejected() {
        // Caesar-shifted Portuguese keeps spaces and length but loses the vowel balance.
        let shifted: String = PT
            .chars()
            .map(|c| if c.is_ascii_lowercase() { (((c as u8 - b'a' + 3) % 26) + b'a') as char } else { c })
            .collect();
        assert!(!assess(&shifted).ok(), "{:?}", assess(&shifted));
    }

    #[test]
    fn code_and_numbers_are_not_flagged() {
        let code = "for f in *.txt; do\n  echo \"$f\" | grep -c linha | sort -n > saida.log\ndone\n".repeat(4);
        assert!(assess(&code).ok(), "{:?}", assess(&code));
        let table = "2024 1.234,56 7.890,12 3.456,78 9.012,34 5.678,90 1.111,22 \n".repeat(6);
        assert!(assess(&table).ok(), "{:?}", assess(&table));
    }

    #[test]
    fn non_latin_script_is_not_judged_by_the_vowel_band() {
        let gr = "Η αρχή της ισότητας δεν απαγορεύει απόλυτα τη διαφορετική νομική μεταχείριση ορισμένων προσώπων, \
            απαιτεί μόνο να υπάρχουν εύλογα και δίκαια κριτήρια για την άνιση μεταχείριση αυτή. "
            .repeat(2);
        assert!(assess(&gr).ok(), "{:?}", assess(&gr));
    }
}
