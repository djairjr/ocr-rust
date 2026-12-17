//! The MCP server: the same binary, a narrow, task-shaped way for an agent to ask for the text of a
//! PDF — `submit`, then `status`, then `result`.
//!
//! * `echo`   — proof that the server answered just now;
//! * `submit` — starts a PDF in the background and returns at once;
//! * `status` — how it is going, read from the record **on disk**;
//! * `result` — the text, always with page numbers, never a path;
//! * `cancel` — stops a running job between pages, keeping every finished page.
//!
//! Why a task and not a long call: a scanned book takes minutes; a call that long is a hung
//! conversation and a dropped connection would throw the work away. The state lives on disk, so any
//! later call, from any session, reads the same truth, and restarting the service loses nothing.
//!
//! The golden rule: over stdio **stdout is the protocol**. Nothing here prints to it; diagnostics go
//! to stderr (`run::run` returns a report instead of printing for exactly this reason).

use crate::{
    emit,
    record::{self, PageRecord, Task},
    run,
};
use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// Largest answer `result` gives in one call (characters of page text). An agent that wants more
/// asks for the next window; returning a whole book would burn its context.
const MAX_CHARS: usize = 40_000;
/// Most hits a term search returns.
const MAX_HITS: usize = 20;

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct EchoParams {
    /// The text that must come back, unchanged.
    pub text: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SubmitParams {
    /// Path to the PDF.
    pub source: String,
    /// Language of the scanned pages, as Tesseract names it (`por`, `eng`, `spa`...). When omitted it
    /// is detected; when detection is not reliable the job stops with a diagnosis and asks for it.
    #[serde(default)]
    pub lang: Option<String>,
    /// Where the record lives. Default: `$OCR_RUST_OUTPUT`, else `output_dir` of the configuration file, else `~/.local/share/ocr-rust/jobs`.
    #[serde(default)]
    pub dir: Option<String>,
    /// Do every page again, ignoring what is already recorded.
    #[serde(default)]
    pub force: bool,
    /// OCR every page, even those with a good text layer.
    #[serde(default)]
    pub force_ocr: bool,
    /// Only these pages: `12` or `10-20`.
    #[serde(default)]
    pub pages: Option<String>,
    /// Read again the pages flagged as needing a person (400 dpi, `best` models if configured),
    /// keeping a new reading only where it is better. Pass `lang` too if the language was wrong.
    #[serde(default)]
    pub retry: bool,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct DocParams {
    /// The job's name: the PDF's file name without the extension.
    pub document: String,
    /// Where the record lives (as in `submit`).
    #[serde(default)]
    pub dir: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ResultParams {
    /// The job's name: the PDF's file name without the extension.
    pub document: String,
    /// Where the record lives (as in `submit`).
    #[serde(default)]
    pub dir: Option<String>,
    /// Return the paragraphs containing this term (case-insensitive), each with its page.
    #[serde(default)]
    pub term: Option<String>,
    /// With `term`: neighbouring paragraphs on each side of a hit, within the page. Default 0.
    #[serde(default)]
    pub context: Option<usize>,
    /// First page of a window.
    #[serde(default)]
    pub from: Option<u32>,
    /// Last page of a window.
    #[serde(default)]
    pub to: Option<u32>,
    /// Only the pages that need a person (low confidence, junk), with their text.
    #[serde(default)]
    pub flagged: bool,
    /// The whole text, up to a size cap; the answer says where to continue.
    #[serde(default)]
    pub full: bool,
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

/// The jobs running in this process. Shared by every session: one may submit and another cancel.
#[derive(Default)]
struct Jobs {
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

#[derive(Clone)]
pub struct Server {
    jobs: Arc<Jobs>,
}

impl Server {
    fn new() -> Self {
        Self { jobs: Arc::new(Jobs::default()) }
    }
}

fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("OCR_RUST_OUTPUT") {
        return PathBuf::from(d);
    }
    if let Some(d) = crate::config::current().and_then(|c| c.output_dir.clone()) {
        return d;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/share/ocr-rust/jobs")
}

fn job_dir(dir: Option<String>) -> PathBuf {
    dir.map(PathBuf::from).unwrap_or_else(data_dir)
}

fn error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn json_result(value: Value) -> CallToolResult {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|e| format!("{{}}\n{e}"));
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_pages(s: &str) -> Result<(u32, u32), String> {
    let num = |t: &str| t.trim().parse::<u32>().map_err(|_| format!("`{t}` is not a page number"));
    match s.split_once('-') {
        Some((a, b)) => Ok((num(a)?, num(b)?)),
        None => num(s).map(|n| (n, n)),
    }
}

// ---------------------------------------------------------------------------
// `result`: a pure function of the record, so it can be tested without a server
// ---------------------------------------------------------------------------

/// What to return from a record.
pub struct Query {
    pub term: Option<String>,
    pub context: usize,
    pub from: Option<u32>,
    pub to: Option<u32>,
    pub flagged: bool,
    pub full: bool,
}

fn page_label(n: u32) -> String {
    format!("p. {n}")
}

fn clip(pages: Vec<(u32, String)>, start_from: u32) -> Value {
    let mut out = Vec::new();
    let mut used = 0usize;
    let mut next: Option<u32> = None;
    for (n, text) in pages {
        let len = text.chars().count();
        if used + len > MAX_CHARS && !out.is_empty() {
            next = Some(n);
            break;
        }
        used += len;
        out.push(json!({ "page": n, "at": page_label(n), "text": text }));
    }
    let mut v = json!({ "from": start_from, "pages": out });
    if let Some(n) = next {
        v["truncated"] = json!(true);
        v["next_from"] = json!(n);
    }
    v
}

pub fn query(recs: &BTreeMap<u32, PageRecord>, q: &Query) -> Value {
    let all: Vec<&PageRecord> = recs.values().collect();
    let paras = emit::pages_to_paragraphs(&all, false);

    if let Some(term) = q.term.as_deref().filter(|t| !t.trim().is_empty()) {
        let needle = term.to_lowercase();
        let mut hits = Vec::new();
        let mut total = 0usize;
        for (page, ps) in &paras {
            for (i, p) in ps.iter().enumerate() {
                if !p.to_lowercase().contains(&needle) {
                    continue;
                }
                total += 1;
                if hits.len() < MAX_HITS {
                    let lo = i.saturating_sub(q.context);
                    let hi = (i + q.context + 1).min(ps.len());
                    hits.push(json!({
                        "page": page,
                        "at": page_label(*page),
                        "text": p,
                        "before": ps[lo..i],
                        "after": ps[i + 1..hi],
                    }));
                }
            }
        }
        return json!({ "term": term, "matches": total, "shown": hits.len(), "hits": hits });
    }

    let page_text = |n: u32, ps: &Vec<String>| (n, ps.join("\n\n"));

    if q.flagged {
        let flagged: Vec<(u32, String)> = paras
            .iter()
            .filter(|(n, _)| recs.get(n).is_some_and(|r| r.needs_person()))
            .map(|(n, ps)| page_text(*n, ps))
            .collect();
        let mut v = clip(flagged, 0);
        v["flags"] = json!(
            recs.values()
                .filter(|r| r.needs_person())
                .map(|r| json!({ "page": r.page, "confidence": r.conf, "flags": r.flags }))
                .collect::<Vec<_>>()
        );
        return v;
    }

    if q.full || q.from.is_some() || q.to.is_some() {
        let from = q.from.unwrap_or(1);
        let to = q.to.unwrap_or(u32::MAX);
        let pages: Vec<(u32, String)> =
            paras.iter().filter(|(n, _)| *n >= from && *n <= to).map(|(n, ps)| page_text(*n, ps)).collect();
        return clip(pages, from);
    }

    // The summary: small, so that asking for it first is free.
    let text_pages = recs.values().filter(|r| r.source == "text").count();
    let flagged: Vec<Value> = recs
        .values()
        .filter(|r| r.needs_person())
        .map(|r| json!({ "page": r.page, "confidence": r.conf, "flags": r.flags }))
        .collect();
    let langs: BTreeMap<&str, usize> = recs.values().filter_map(|r| r.lang.as_deref()).fold(BTreeMap::new(), |mut m, l| {
        *m.entry(l).or_default() += 1;
        m
    });
    let sample = |r: Option<&PageRecord>| {
        r.map(|r| {
            let t: String = emit::pages_to_paragraphs(&[r], true)
                .into_iter()
                .flat_map(|(_, ps)| ps)
                .next()
                .unwrap_or_default()
                .chars()
                .take(160)
                .collect();
            json!({ "page": r.page, "at": page_label(r.page), "text": t })
        })
    };
    json!({
        "pages_recorded": recs.len(),
        "from_text_layer": text_pages,
        "from_ocr": recs.len() - text_pages,
        "languages": langs,
        "pages_needing_a_person": flagged,
        "first": sample(recs.values().next()),
        "last": sample(recs.values().next_back()),
        "hint": "ask again with `term`, `from`/`to`, `flagged` or `full`",
    })
}

// ---------------------------------------------------------------------------
// The tools
// ---------------------------------------------------------------------------

#[tool_router]
impl Server {
    #[tool(
        description = "Returns the received text together with the instant of the call. Living proof that the server answered just now."
    )]
    fn echo(&self, Parameters(EchoParams { text }): Parameters<EchoParams>) -> String {
        format!("{text} | echo at {} | pid {}", now_secs(), std::process::id())
    }

    #[tool(
        description = "Starts reading a PDF in the background and returns at once. Pages with a good text layer are extracted; scanned pages are OCR'd. One job at a time; pages already recorded are never redone. Follow with `status`, then `result`."
    )]
    fn submit(&self, Parameters(p): Parameters<SubmitParams>) -> Result<CallToolResult, McpError> {
        let source = PathBuf::from(&p.source);
        if !source.is_file() {
            return Ok(error(format!("{} is not a file", source.display())));
        }
        let name = match source.file_stem().and_then(|s| s.to_str()) {
            Some(n) => n.to_string(),
            None => return Ok(error("the file has no name to name the job after")),
        };
        let pages = match p.pages.as_deref().map(parse_pages).transpose() {
            Ok(x) => x,
            Err(e) => return Ok(error(e)),
        };
        let dir = job_dir(p.dir);

        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut running = self.jobs.running.lock().unwrap();
            if let Some(other) = running.keys().next() {
                return Ok(error(format!(
                    "a job is already running (`{other}`); wait for it or cancel it. Pages already recorded are never redone."
                )));
            }
            running.insert(name.clone(), cancel.clone());
        }

        let opts = run::Options {
            input: source,
            format: emit::Format::Txt,
            output: None,
            output_dir: dir.clone(),
            lang: p.lang,
            tessdata: None,
            tessdata_best: None,
            pdfium: None,
            force: p.force,
            force_ocr: p.force_ocr,
            keep_headers: crate::config::current().and_then(|c| c.keep_headers).unwrap_or(false),
            retry: p.retry,
            pages,
            inspect: false,
            jobs: None,
        };
        let jobs = self.jobs.clone();
        let job_name = name.clone();
        std::thread::spawn(move || {
            let result = run::run(&opts, &cancel);
            if let Err(e) = result {
                // The process is not a command line: nobody sees the exit code, so the failure is
                // written where `status` reads it.
                eprintln!("ocr-rust mcp: job {job_name} failed: {e}");
                let path = opts.output_dir.join(format!("{job_name}.task.json"));
                let mut task = Task::read(&path).unwrap_or_default();
                task.state = "failed".into();
                task.diagnosis = Some(e.to_string());
                let _ = std::fs::create_dir_all(&opts.output_dir);
                let _ = task.write(&path);
            }
            jobs.running.lock().unwrap().remove(&job_name);
        });

        Ok(json_result(json!({
            "job": name,
            "state": "running",
            "dir": dir.display().to_string(),
            "next": "call `status` with this document name",
        })))
    }

    #[tool(
        description = "How a job is going, read from the record on disk: state (running, finished, cancelled, needs_lang, failed), pages, pages recorded, pages needing a person, language. `needs_lang` carries a diagnosis and asks for `lang` on a new `submit`."
    )]
    fn status(&self, Parameters(DocParams { document, dir }): Parameters<DocParams>) -> Result<CallToolResult, McpError> {
        let dir = job_dir(dir);
        let task_path = dir.join(format!("{document}.task.json"));
        let task = match Task::read(&task_path) {
            Ok(t) => t,
            Err(e) => return Ok(error(format!("no job `{document}` in {}: {e}", dir.display()))),
        };
        let recorded = record::load(&dir.join(format!("{document}.pages.jsonl"))).map(|m| m.len()).unwrap_or(0);
        let running = self.jobs.running.lock().unwrap().contains_key(&document);
        Ok(json_result(json!({
            "document": document,
            "dir": dir.display().to_string(),
            "running": running,
            // What the record says. A job that died leaves `running` here with nobody behind it;
            // the field above is the in-memory truth.
            "state": task.state,
            "pages": task.pages,
            "pages_recorded": recorded,
            "pages_needing_a_person": task.flagged,
            "language": task.lang,
            "diagnosis": task.diagnosis,
        })))
    }

    #[tool(
        description = "The text of a job, always with page numbers (`at: \"p. 12\"`). No arguments: a summary (pages, source, languages, pages needing a person, first and last paragraph). `term` (+ `context`): the paragraphs containing it. `from`/`to`: a window of pages. `flagged`: only the pages that need a person. `full`: everything, capped; the answer says where to continue."
    )]
    fn result(&self, Parameters(p): Parameters<ResultParams>) -> Result<CallToolResult, McpError> {
        let dir = job_dir(p.dir);
        let path = dir.join(format!("{}.pages.jsonl", p.document));
        let recs = match record::load(&path) {
            Ok(r) => r,
            Err(e) => return Ok(error(format!("no record for `{}` in {}: {e}", p.document, dir.display()))),
        };
        let q = Query {
            term: p.term,
            context: p.context.unwrap_or(0),
            from: p.from,
            to: p.to,
            flagged: p.flagged,
            full: p.full,
        };
        Ok(json_result(query(&recs, &q)))
    }

    #[tool(
        description = "Stops a running job after the page in progress, keeping every finished page. The next `submit` of the same PDF continues from there."
    )]
    fn cancel(&self, Parameters(DocParams { document, .. }): Parameters<DocParams>) -> Result<CallToolResult, McpError> {
        match self.jobs.running.lock().unwrap().get(&document) {
            Some(flag) => {
                flag.store(true, Ordering::Relaxed);
                Ok(json_result(json!({ "document": document, "cancelling": true })))
            }
            None => Ok(error(format!("`{document}` is not running in this process"))),
        }
    }
}

// The handler is separate from the router only to name the server: `serverInfo` says `ocr-rust`,
// with the version of Cargo.toml, instead of the framework's name.
#[tool_handler(name = "ocr-rust")]
impl ServerHandler for Server {}

// ---------------------------------------------------------------------------
// Transports
// ---------------------------------------------------------------------------

pub fn serve(transport: &str, address: &str) -> Result<(), Box<dyn std::error::Error>> {
    crate::config::get().map_err(|e| format!("configuration: {e}"))?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    match transport {
        "stdio" => rt.block_on(async {
            eprintln!("ocr-rust mcp: stdio (pid {})", std::process::id());
            let service = Server::new().serve(stdio()).await?;
            service.waiting().await?;
            Ok(())
        }),
        "http" => rt.block_on(serve_http(address)),
        other => Err(format!("unknown transport `{other}`: use stdio or http").into()),
    }
}

async fn serve_http(address: &str) -> Result<(), Box<dyn std::error::Error>> {
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    };
    // One job table for the whole process, so a session may submit and another may cancel.
    let jobs = Arc::new(Jobs::default());
    let service: StreamableHttpService<Server, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(Server { jobs: jobs.clone() }),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    );
    let app = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind(address).await?;
    eprintln!("ocr-rust mcp: serving on http://{address}/mcp (pid {})", std::process::id());
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(page: u32, source: &str, text: &str, flags: &[&str]) -> PageRecord {
        PageRecord {
            page,
            source: source.into(),
            lang: Some("por".into()),
            lang_by: Some("user".into()),
            conf: if source == "ocr" { Some(60) } else { None },
            flags: flags.iter().map(|s| s.to_string()).collect(),
            secs: 0.0,
            text: text.into(),
        }
    }

    fn book() -> BTreeMap<u32, PageRecord> {
        [
            rec(1, "text", "O estigma associado às doenças mentais.\n\nOutro parágrafo sobre tabu.", &[]),
            rec(2, "text", "A isonomia é um direito fundamental.\n\nO Estado deve agir.", &[]),
            rec(3, "ocr", "t0do borrad0 aqui", &["low_conf"]),
        ]
        .into_iter()
        .map(|r| (r.page, r))
        .collect()
    }

    fn q() -> Query {
        Query { term: None, context: 0, from: None, to: None, flagged: false, full: false }
    }

    #[test]
    fn term_hits_carry_their_page_and_context() {
        let v = query(&book(), &Query { term: Some("TABU".into()), context: 1, ..q() });
        assert_eq!(v["matches"], 1);
        assert_eq!(v["hits"][0]["page"], 1);
        assert_eq!(v["hits"][0]["at"], "p. 1");
        assert_eq!(v["hits"][0]["before"][0], "O estigma associado às doenças mentais.");
    }

    #[test]
    fn a_window_of_pages_is_returned_with_numbers() {
        let v = query(&book(), &Query { from: Some(2), to: Some(2), ..q() });
        assert_eq!(v["pages"].as_array().unwrap().len(), 1);
        assert_eq!(v["pages"][0]["page"], 2);
    }

    #[test]
    fn flagged_returns_only_the_pages_that_need_a_person() {
        let v = query(&book(), &Query { flagged: true, ..q() });
        assert_eq!(v["pages"].as_array().unwrap().len(), 1);
        assert_eq!(v["pages"][0]["page"], 3);
        assert_eq!(v["flags"][0]["flags"][0], "low_conf");
    }

    #[test]
    fn the_summary_is_small_and_names_what_needs_a_person() {
        let v = query(&book(), &q());
        assert_eq!(v["pages_recorded"], 3);
        assert_eq!(v["from_text_layer"], 2);
        assert_eq!(v["pages_needing_a_person"][0]["page"], 3);
        assert!(v.to_string().len() < 1024);
    }

    #[test]
    fn a_long_answer_is_cut_and_says_where_to_continue() {
        let big: BTreeMap<u32, PageRecord> = (1..=6u32)
            .map(|n| (n, rec(n, "text", &format!("{}\n", format!("palavra{} ", "x".repeat(n as usize)).repeat(1500)), &[])))
            .collect();
        let v = query(&big, &Query { full: true, ..q() });
        assert_eq!(v["truncated"], true);
        assert!(v["next_from"].as_u64().unwrap() > 1);
    }
}
