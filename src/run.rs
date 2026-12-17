//! One document, end to end: the text layer where it is good, OCR where it is not, one record per
//! page, then the output derived from the record.

use crate::{
    emit::{self, Format},
    lang, ocr, paths,
    pdf::{Pdf, Result},
    quality,
    record::{PageRecord, Registry, Task},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, mpsc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const DPI: f32 = 300.0;
/// A retried page is rendered larger: the first reading at 300 dpi is what failed.
const RETRY_DPI: f32 = 400.0;
/// Below this mean confidence a page is read again with the better model, and flagged if it stays.
const LOW_CONF: i32 = 70;
/// Pages OCR'd to find the language when nothing else decides.
const SAMPLE_PAGES: usize = 3;
/// Text-layer pages that must agree before they decide the language of the scanned ones.
const MIN_TEXT_PAGES_FOR_LANG: usize = 3;

pub struct Options {
    pub input: PathBuf,
    pub format: Format,
    /// `-` for standard output, a path, or `None` for `<output_dir>/<stem>.<ext>`.
    pub output: Option<String>,
    pub output_dir: PathBuf,
    pub lang: Option<String>,
    pub tessdata: Option<PathBuf>,
    pub tessdata_best: Option<PathBuf>,
    pub pdfium: Option<PathBuf>,
    pub force: bool,
    pub force_ocr: bool,
    pub keep_headers: bool,
    /// Read again the pages a person was asked to look at, at a higher resolution, and keep the
    /// new reading only where it is better.
    pub retry: bool,
    pub pages: Option<(u32, u32)>,
    pub inspect: bool,
    /// OCR workers; `None` is half the hardware threads.
    pub jobs: Option<usize>,
}

/// What a run produced. The command line prints it; the MCP server must not, because over stdio
/// standard output is the protocol.
pub struct Report {
    pub code: i32,
    /// The file written, when the output went to a file.
    pub file: Option<PathBuf>,
    /// The output itself, when it was asked for on standard output (`-o -`).
    pub stdout: Option<String>,
}

impl Report {
    fn code(code: i32) -> Self {
        Self { code, file: None, stdout: None }
    }
}

/// Exit codes, one meaning across the family: 0 done, 1 a person is needed, 2 could not be done.
pub const DONE: i32 = 0;
pub const NEEDS_PERSON: i32 = 1;

fn installed_languages(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()? == "traineddata" {
                Some(p.file_stem()?.to_string_lossy().into_owned())
            } else {
                None
            }
        })
        .collect();
    v.sort();
    v
}

/// The language chain: the caller, then the text layer, then a script-model OCR sample.
/// `Err` carries the diagnosis for the person who has to choose.
fn decide_language(
    opts: &Options,
    pdf: &Pdf,
    reg: &Registry,
    tessdata: &Path,
    ocr_pages: &[u32],
) -> std::result::Result<(String, &'static str), String> {
    if let Some(l) = &opts.lang {
        return Ok((l.clone(), "user"));
    }
    let mut log = vec!["- user: no --lang given".to_string()];

    // A retry is about pages already read: the language those readings used is the one to keep,
    // unless the person names another with --lang.
    if opts.retry {
        let mut votes: HashMap<&str, usize> = HashMap::new();
        for r in reg.done.values().filter(|r| r.source == "ocr") {
            if let Some(l) = r.lang.as_deref() {
                *votes.entry(l).or_default() += 1;
            }
        }
        if let Some((l, _)) = votes.iter().max_by_key(|(_, n)| **n) {
            return Ok((l.to_string(), "record"));
        }
    }

    // Step 3: the pages that have a text layer.
    let mut votes: HashMap<&str, usize> = HashMap::new();
    for r in reg.done.values().filter(|r| r.source == "text") {
        if let Some(l) = r.lang.as_deref() {
            *votes.entry(l).or_default() += 1;
        }
    }
    match votes.iter().max_by_key(|(_, n)| **n) {
        Some((l, n)) if *n >= MIN_TEXT_PAGES_FOR_LANG => return Ok((l.to_string(), "text-layer")),
        Some((l, n)) => log.push(format!("- text layer: `{l}` on {n} page(s); need {MIN_TEXT_PAGES_FOR_LANG} agreeing")),
        None => log.push("- text layer: no page with a usable text layer".into()),
    }

    // Step 4: what the document says about itself, if that language is installed.
    match lang::declared(&opts.input) {
        Some(l) if tessdata.join(format!("{l}.traineddata")).is_file() => return Ok((l, "metadata")),
        Some(l) => log.push(format!("- metadata: /Lang names `{l}`, which has no model in {}", tessdata.display())),
        None => log.push("- metadata: no usable /Lang in the document".into()),
    }

    // Step 5: OCR a few pages with the Latin-script model and detect on what comes out.
    let engine = match ocr::Engine::new(tessdata, "Latin") {
        Ok(e) => e,
        Err(e) => {
            log.push(format!("- ocr sample: the script model `Latin` is not available ({e})"));
            return Err(diagnosis(&log, tessdata));
        }
    };
    let step = (ocr_pages.len() / SAMPLE_PAGES).max(1);
    let sample: Vec<u32> = ocr_pages.iter().step_by(step).take(SAMPLE_PAGES).copied().collect();
    let mut text = String::new();
    for p in &sample {
        if let Ok((px, w, h)) = pdf.render_gray(*p, DPI)
            && let Ok((t, _)) = engine.read(&px, w, h) {
                text.push_str(&t);
                text.push('\n');
            }
    }
    match lang::decide(&text) {
        Ok(d) => Ok((d.code, "ocr-sample")),
        Err(why) => {
            let shown: String = text.split_whitespace().take(40).collect::<Vec<_>>().join(" ");
            log.push(format!("- ocr sample: pages {sample:?}: {why}"));
            log.push(format!("  text read: \"{shown} ...\""));
            Err(diagnosis(&log, tessdata))
        }
    }
}

fn diagnosis(log: &[String], tessdata: &Path) -> String {
    format!(
        "The language of this document could not be decided reliably:\n{}\n\nInstalled languages in {}: {}\n\nRun again with --lang <code> (for example --lang por).",
        log.join("\n"),
        tessdata.display(),
        installed_languages(tessdata).join(" ")
    )
}

struct Work {
    n: u32,
    flags: Vec<String>,
    px: Vec<u8>,
    w: u32,
    h: u32,
    rendered: Instant,
}

/// Half the hardware threads, at least one: the rest is for PDFium, the desk and the Wi-Fi.
fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
}

fn ocr_worker(
    rx: &Mutex<mpsc::Receiver<Work>>,
    tx: &mpsc::Sender<std::result::Result<PageRecord, String>>,
    tessdata: &Path,
    best_dir: Option<&Path>,
    lang_code: &str,
    lang_by: &'static str,
) {
    let engines = ocr::Engine::new(tessdata, lang_code)
        .and_then(|fast| Ok((fast, best_dir.map(|d| ocr::Engine::new(d, lang_code)).transpose()?)));
    let (fast, best) = match engines {
        Ok(e) => e,
        Err(e) => {
            let _ = tx.send(Err(e.to_string()));
            return;
        }
    };
    loop {
        // The lock is held only while waiting for a page, never while reading it.
        let job = match rx.lock().map(|r| r.recv()) {
            Ok(Ok(j)) => j,
            _ => return,
        };
        let Work { n, mut flags, px, w, h, rendered } = job;
        let read = fast.read(&px, w, h).map_err(|e| format!("page {n}: {e}"));
        let (mut text, mut conf) = match read {
            Ok(x) => x,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        if conf < LOW_CONF && !text.trim().is_empty()
            && let Some(b) = &best
                && let Ok((t2, c2)) = b.read(&px, w, h) {
                    flags.push("retried_best".into());
                    if c2 > conf {
                        (text, conf) = (t2, c2);
                    }
                }
        if text.trim().is_empty() {
            flags.push("empty".into());
        } else {
            if conf < LOW_CONF {
                flags.push("low_conf".into());
            }
            if let Some(why) = quality::assess(&crate::clean::normalize(&text)).reason.filter(|r| *r != "short") {
                flags.push(format!("ocr_junk:{why}"));
            }
        }
        let rec = PageRecord {
            page: n,
            source: "ocr".into(),
            lang: Some(lang_code.to_string()),
            lang_by: Some(lang_by.into()),
            conf: Some(conf),
            flags,
            secs: rendered.elapsed().as_secs_f32(),
            text,
        };
        if tx.send(Ok(rec)).is_err() {
            return;
        }
    }
}

/// Why each page would be read from the text layer or sent to OCR.
fn inspect(pdf: &Pdf, first: u32, last: u32) -> i32 {
    println!("page\tchars\tjunk\tvowel\tspaced\tverdict");
    let (mut text, mut ocr) = (0, 0);
    for n in first..=last {
        let q = quality::assess(&crate::clean::normalize(&pdf.text(n)));
        let f = |v: Option<f32>| v.map_or("-".to_string(), |x| format!("{x:.2}"));
        let verdict = match q.reason {
            None => {
                text += 1;
                "text".to_string()
            }
            Some(r) => {
                ocr += 1;
                format!("ocr ({r})")
            }
        };
        println!("{n}\t{}\t{:.3}\t{}\t{}\t{verdict}", q.chars, q.junk, f(q.vowel), f(q.spaced));
    }
    eprintln!("{text} page(s) from the text layer, {ocr} to OCR");
    DONE
}

pub fn run(opts: &Options, cancel: &AtomicBool) -> Result<Report> {
    let pdfium = paths::find_pdfium(opts.pdfium.as_deref())?;
    let pdf = Pdf::open(&pdfium, &opts.input)?;
    let total = pdf.page_count();
    let (first, last) = opts.pages.map_or((1, total), |(a, b)| (a.max(1), b.min(total)));
    if first > last {
        return Err(format!("page range is empty: the document has {total} pages").into());
    }

    if opts.inspect {
        return Ok(Report::code(inspect(&pdf, first, last)));
    }

    let stem = opts.input.file_stem().and_then(|s| s.to_str()).unwrap_or("document").to_string();
    std::fs::create_dir_all(&opts.output_dir)?;
    let reg_path = opts.output_dir.join(format!("{stem}.pages.jsonl"));
    let task_path = opts.output_dir.join(format!("{stem}.task.json"));
    let mut reg = Registry::open(&reg_path, opts.force)?;
    let mut task = Task {
        input: opts.input.display().to_string(),
        pages: total,
        state: "running".into(),
        ..Default::default()
    };
    task.write(&task_path)?;

    // Phase 1: the text layer, which is cheap. Pages it cannot serve are queued for OCR.
    let mut ocr_pages: Vec<(u32, Vec<String>)> = Vec::new();
    for n in first..=last {
        if let Some(old) = reg.done.get(&n) {
            if opts.retry && old.needs_person() {
                ocr_pages.push((n, vec!["retried".to_string()]));
            }
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let t = Instant::now();
        let prep = quality::prepare(&crate::clean::normalize(&pdf.text(n)));
        let q = quality::assess_prepared(&prep);
        if !opts.force_ocr && q.ok() {
            let det = lang::decide(&prep.text).ok();
            // Information, not a defect: symbols the PDF has no Unicode value for were dropped.
            let flags = if prep.dropped > 0 { vec![format!("symbols_dropped:{}", prep.dropped)] } else { vec![] };
            reg.append(PageRecord {
                page: n,
                source: "text".into(),
                lang: det.map(|d| d.code),
                lang_by: Some("text-layer".into()),
                conf: None,
                flags,
                secs: t.elapsed().as_secs_f32(),
                text: prep.text,
            })?;
        } else {
            let mut flags = Vec::new();
            if let Some(why) = q.reason.filter(|r| *r != "short") {
                flags.push(format!("text_layer_rejected:{why}"));
            }
            ocr_pages.push((n, flags));
        }
    }
    let n_text = reg.done.values().filter(|r| r.source == "text").count();
    eprintln!("{} pages: {n_text} from the text layer, {} to OCR", last - first + 1, ocr_pages.len());

    // Phase 2: OCR.
    let mut cancelled = cancel.load(Ordering::Relaxed);
    if !ocr_pages.is_empty() && !cancelled {
        let tessdata = paths::find_tessdata(opts.tessdata.as_deref())?;
        let nums: Vec<u32> = ocr_pages.iter().map(|(n, _)| *n).collect();
        let (lang_code, lang_by) = match decide_language(opts, &pdf, &reg, &tessdata, &nums) {
            Ok(x) => x,
            Err(diag) => {
                eprintln!("{diag}");
                task.state = "needs_lang".into();
                task.diagnosis = Some(diag);
                task.recorded = reg.done.len();
                task.write(&task_path)?;
                return Ok(Report::code(NEEDS_PERSON));
            }
        };
        task.lang = Some(lang_code.clone());
        eprintln!("language: {lang_code} (decided by {lang_by})");
        // One engine per worker, created inside the worker: Tesseract instances are independent,
        // PDFium is not, so rendering stays on this thread and only the reading is spread out.
        let cfg_jobs = crate::config::current().and_then(|c| c.jobs);
        let jobs = opts.jobs.or(cfg_jobs).unwrap_or_else(default_jobs).clamp(1, ocr_pages.len());
        eprintln!("ocr: {jobs} worker(s)");
        let cfg_best = crate::config::current().and_then(|c| c.tessdata_best.clone());
        let best_path = opts.tessdata_best.clone().or(cfg_best);
        let best_dir = best_path.as_deref();
        let (work_tx, work_rx) = mpsc::sync_channel::<Work>(jobs * 2);
        let work_rx = Arc::new(Mutex::new(work_rx));
        let (done_tx, done_rx) = mpsc::channel::<std::result::Result<PageRecord, String>>();
        let mut failure: Option<String> = None;
        let mut record = |reg: &mut Registry, r: std::result::Result<PageRecord, String>| -> Result<()> {
            match r {
                Ok(rec) => {
                    // A retry replaces a reading only by a better one; otherwise the record keeps
                    // what it had, and the page stays flagged for the person.
                    if rec.flags.iter().any(|f| f == "retried") {
                        let old = reg.done.get(&rec.page).and_then(|o| o.conf).unwrap_or(0);
                        if rec.conf.unwrap_or(0) <= old {
                            eprintln!("page {}/{total}: retry no better (conf {} vs {old}), kept", rec.page, rec.conf.unwrap_or(0));
                            return Ok(());
                        }
                    }
                    eprintln!(
                        "page {}/{total}: ocr {:.1}s conf {}{}",
                        rec.page,
                        rec.secs,
                        rec.conf.unwrap_or(0),
                        if rec.flags.is_empty() { String::new() } else { format!(" [{}]", rec.flags.join(",")) }
                    );
                    reg.append(rec)?;
                }
                Err(e) => failure = failure.take().or(Some(e)),
            }
            Ok(())
        };
        std::thread::scope(|scope| -> Result<()> {
            for _ in 0..jobs {
                let (rx, tx) = (work_rx.clone(), done_tx.clone());
                let (tessdata, lang_code) = (&tessdata, &lang_code);
                scope.spawn(move || ocr_worker(&rx, &tx, tessdata, best_dir, lang_code, lang_by));
            }
            // Only the workers hold the receiver now: if they all die, `send` fails instead of
            // blocking for ever.
            drop(work_rx);
            drop(done_tx);
            for (n, flags) in ocr_pages {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let t = Instant::now();
                let dpi = if flags.iter().any(|f| f == "retried") { RETRY_DPI } else { DPI };
                let (px, w, h) = pdf.render_gray(n, dpi)?;
                if work_tx.send(Work { n, flags, px, w, h, rendered: t }).is_err() {
                    break;
                }
                while let Ok(r) = done_rx.try_recv() {
                    record(&mut reg, r)?;
                }
            }
            drop(work_tx);
            for r in done_rx {
                record(&mut reg, r)?;
            }
            Ok(())
        })?;
        if let Some(e) = failure {
            return Err(e.into());
        }
    }

    // Output, derived from the record, for whatever was finished.
    let recs: Vec<&PageRecord> = reg.done.range(first..=last).map(|(_, r)| r).collect();
    task.recorded = reg.done.len();
    task.flagged = recs.iter().filter(|r| r.needs_person()).map(|r| r.page).collect();
    task.state = if cancelled { "cancelled" } else { "finished" }.into();
    task.write(&task_path)?;

    let body = emit::render(&recs, opts.format, opts.keep_headers);
    let code = if cancelled || !task.flagged.is_empty() { NEEDS_PERSON } else { DONE };
    let mut report = Report::code(code);
    match opts.output.as_deref() {
        Some("-") => report.stdout = Some(body),
        other => {
            let path = other
                .map(PathBuf::from)
                .unwrap_or_else(|| opts.output_dir.join(format!("{stem}.{}", opts.format.ext())));
            std::fs::write(&path, body)?;
            report.file = Some(path);
        }
    }
    eprintln!("record: {}", reg.path().display());
    if !task.flagged.is_empty() {
        eprintln!("pages that need a person: {:?}", task.flagged);
    }
    Ok(report)
}
