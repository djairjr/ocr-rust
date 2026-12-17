//! Language: one language per page, decided by a chain that ends in "ask the user", never in a
//! default. This module is the detector and the mapping to Tesseract's codes.

#[derive(Debug, Clone)]
pub struct Detection {
    /// Tesseract's code (`por`, `eng`, `spa`, ...).
    pub code: String,
    pub confidence: f64,
    pub reliable: bool,
}

/// whatlang speaks ISO 639-3, as Tesseract mostly does. The exceptions are mapped here.
fn to_tesseract(iso3: &str) -> String {
    match iso3 {
        "cmn" => "chi_sim".into(),
        "nob" => "nor".into(),
        other => other.into(),
    }
}

/// The document's own declaration, the `/Lang` entry of its catalog (RFC 5646: `pt-BR`, `en`, `la`).
/// Tagged-PDF producers set it on purpose; it is a claim, not a measurement, so the chain records
/// it as `metadata` and lets `--lang` overrule it. `None` when absent, unreadable or not mapped.
pub fn declared(file: &std::path::Path) -> Option<String> {
    let doc = lopdf::Document::load(file).ok()?;
    let root = doc.trailer.get(b"Root").ok()?;
    let catalog = doc.dereference(root).ok()?.1.as_dict().ok()?;
    let raw = catalog.get(b"Lang").ok()?;
    let bytes = doc.dereference(raw).ok()?.1.as_str().ok()?;
    from_bcp47(&decode_text(bytes))
}

/// PDF text strings are PDFDocEncoding (ASCII for any language tag) or UTF-16BE with a BOM.
fn decode_text(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        b.iter().map(|&c| c as char).collect()
    }
}

/// Tesseract's code for a language tag, by its primary subtag. Only languages Tesseract has a model
/// for are listed; anything else is `None`, which sends the chain to its next step.
pub fn from_bcp47(tag: &str) -> Option<String> {
    let primary = tag.trim().split(['-', '_']).next()?.to_ascii_lowercase();
    let code = match primary.as_str() {
        "pt" | "por" => "por",
        "en" | "eng" => "eng",
        "es" | "spa" => "spa",
        "fr" | "fra" | "fre" => "fra",
        "de" | "deu" | "ger" => "deu",
        "it" | "ita" => "ita",
        "nl" | "nld" | "dut" => "nld",
        "la" | "lat" => "lat",
        "ca" | "cat" => "cat",
        "gl" | "glg" => "glg",
        "ro" | "ron" | "rum" => "ron",
        "sv" | "swe" => "swe",
        "da" | "dan" => "dan",
        "nb" | "nn" | "no" | "nor" => "nor",
        "fi" | "fin" => "fin",
        "pl" | "pol" => "pol",
        "cs" | "ces" | "cze" => "ces",
        "hu" | "hun" => "hun",
        "tr" | "tur" => "tur",
        "ru" | "rus" => "rus",
        "uk" | "ukr" => "ukr",
        "el" | "ell" | "gre" => "ell",
        "he" | "heb" => "heb",
        "ar" | "ara" => "ara",
        "hi" | "hin" => "hin",
        "ja" | "jpn" => "jpn",
        "ko" | "kor" => "kor",
        "zh" | "zho" | "chi" => if tag.to_ascii_lowercase().contains("hant") || tag.ends_with("TW") { "chi_tra" } else { "chi_sim" },
        _ => return None,
    };
    Some(code.into())
}

pub fn detect(text: &str) -> Option<Detection> {
    let info = whatlang::detect(text)?;
    Some(Detection {
        code: to_tesseract(info.lang().code()),
        confidence: info.confidence(),
        reliable: info.is_reliable(),
    })
}

/// A detection is accepted only when the detector calls it reliable, is confident, and had enough
/// text to be: a guess on three words is the failure this chain exists to avoid.
pub const MIN_DETECT_CHARS: usize = 200;
pub const MIN_CONFIDENCE: f64 = 0.8;

pub fn decide(text: &str) -> Result<Detection, String> {
    let n = text.chars().filter(|c| !c.is_whitespace()).count();
    if n < MIN_DETECT_CHARS {
        return Err(format!("only {n} characters of text to judge by (need {MIN_DETECT_CHARS})"));
    }
    match detect(text) {
        Some(d) if d.reliable && d.confidence >= MIN_CONFIDENCE => Ok(d),
        Some(d) => Err(format!(
            "best guess `{}`, confidence {:.2}, reliable={} (need reliable and >= {MIN_CONFIDENCE})",
            d.code, d.confidence, d.reliable
        )),
        None => Err("the detector found no language".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portuguese_english_spanish_are_recognised() {
        let pt = "O princípio da isonomia, direito fundamental positivado na Constituição de 1988, não proíbe de maneira absoluta o tratamento legal distinto entre determinadas pessoas, apenas demanda que existam critérios razoáveis e justos para determinados tratamentos desiguais, como já acontece em diversas situações.";
        let en = "The principle of equality is a fundamental right and an interpretive guide for the other constitutional clauses; it does not forbid, in an absolute way, a different legal treatment between certain persons, it only demands that reasonable and fair criteria exist for such treatment.";
        let es = "Se pueden mover de forma bella y grácil; no todos poseemos la capacidad de moverlas con belleza, pero podemos intentarlo. Que los movimientos de las manos sean amplios, curvos y no en líneas quebradas, y mantenerlos relajados ayuda a la misdirección mental.";
        assert_eq!(decide(pt).unwrap().code, "por");
        assert_eq!(decide(en).unwrap().code, "eng");
        assert_eq!(decide(es).unwrap().code, "spa");
    }

    #[test]
    fn language_tags_map_to_tesseract_codes() {
        assert_eq!(from_bcp47("pt-BR").as_deref(), Some("por"));
        assert_eq!(from_bcp47("en_US").as_deref(), Some("eng"));
        assert_eq!(from_bcp47("la").as_deref(), Some("lat"));
        assert_eq!(from_bcp47("zh-Hant").as_deref(), Some("chi_tra"));
        assert_eq!(from_bcp47("tlh"), None);
        assert_eq!(from_bcp47(""), None);
    }

    fn pdf_with_lang(lang: Option<&str>) -> std::path::PathBuf {
        use lopdf::{Document, Object, dictionary};
        let mut doc = Document::with_version("1.7");
        let pages = doc.add_object(dictionary! { "Type" => "Pages", "Kids" => vec![], "Count" => 0 });
        let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages };
        if let Some(l) = lang {
            catalog.set("Lang", Object::string_literal(l));
        }
        let root = doc.add_object(catalog);
        doc.trailer.set("Root", root);
        let path = std::env::temp_dir().join(format!("ocr-rust-lang-{}-{}.pdf", std::process::id(), lang.unwrap_or("none")));
        doc.save(&path).unwrap();
        path
    }

    #[test]
    fn the_declared_language_is_read_from_the_catalog() {
        let with = pdf_with_lang(Some("pt-BR"));
        let without = pdf_with_lang(None);
        assert_eq!(declared(&with).as_deref(), Some("por"));
        assert_eq!(declared(&without), None);
        assert_eq!(declared(std::path::Path::new("/does/not/exist.pdf")), None);
        std::fs::remove_file(with).ok();
        std::fs::remove_file(without).ok();
    }

    #[test]
    fn too_little_text_is_refused_not_guessed() {
        assert!(decide("Olá, tudo bem?").is_err());
    }
}
