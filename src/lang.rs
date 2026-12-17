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
    fn too_little_text_is_refused_not_guessed() {
        assert!(decide("Olá, tudo bem?").is_err());
    }
}
