//! The MCP surface under a real client: rmcp's own client, over stdio, against the built binary.
//!
//! A server that answers a hand-written JSON-RPC script is not proven: keepalive, lifecycle and
//! version negotiation only show up under a real client.
//!
//! It needs a scanned PDF, a longer one, the PDFium library and the language data, none of which
//! belong in the repository, so it runs only when they are named:
//!
//!   OCR_RUST_TEST_SCANNED=a.pdf OCR_RUST_TEST_LONG=b.pdf \
//!   OCR_RUST_PDFIUM=third_party/pdfium/lib/libpdfium.so OCR_RUST_TESSDATA=<dir with eng.traineddata> \
//!   cargo test --release --test mcp_stdio -- --nocapture
//!
//! The scanned PDF must be at least 8 pages long and in English; the long one at least 20 pages.

use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    transport::TokioChildProcess,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The result as the wire shows it: robust to how the client crate names its types.
fn wire(res: &CallToolResult) -> Value {
    serde_json::to_value(res).expect("a tool result serialises")
}

fn is_error(res: &CallToolResult) -> bool {
    wire(res)["isError"].as_bool().unwrap_or(false)
}

fn text(res: &CallToolResult) -> String {
    wire(res)["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

fn body(res: &CallToolResult) -> Value {
    serde_json::from_str(&text(res)).unwrap_or(Value::String(text(res)))
}

fn args(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().expect("arguments are an object").clone()
}

#[tokio::test]
async fn the_mcp_surface_under_a_real_client() {
    let (Some(scanned), Some(long), Some(_), Some(_)) = (
        env("OCR_RUST_TEST_SCANNED"),
        env("OCR_RUST_TEST_LONG"),
        env("OCR_RUST_PDFIUM"),
        env("OCR_RUST_TESSDATA"),
    ) else {
        eprintln!("skipped: set OCR_RUST_TEST_SCANNED, OCR_RUST_TEST_LONG, OCR_RUST_PDFIUM and OCR_RUST_TESSDATA");
        return;
    };
    let out = std::env::temp_dir().join(format!("ocr-rust-mcp-{}", std::process::id()));
    let dir = out.display().to_string();

    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_ocr-rust"));
    cmd.arg("mcp");
    let client = ().serve(TokioChildProcess::new(cmd).expect("the server starts")).await.expect("handshake");

    let call = |name: &'static str, a: Value| {
        let client = &client;
        async move {
            client
                .call_tool(CallToolRequestParams::new(name).with_arguments(args(a)))
                .await
                .unwrap_or_else(|e| panic!("{name}: {e}"))
        }
    };
    let wait = |doc: String, states: &'static [&'static str]| {
        let (client, dir) = (&client, dir.clone());
        async move {
            let t = Instant::now();
            loop {
                let r = client
                    .call_tool(CallToolRequestParams::new("status").with_arguments(args(json!({"document": doc, "dir": dir}))))
                    .await
                    .expect("status");
                let b = body(&r);
                if b["running"] == false && states.contains(&b["state"].as_str().unwrap_or("")) {
                    return b;
                }
                assert!(t.elapsed() < Duration::from_secs(150), "timed out waiting for {doc}: {b}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    };
    let stem = |p: &str| std::path::Path::new(p).file_stem().unwrap().to_string_lossy().into_owned();

    let tools = client.list_all_tools().await.expect("tools/list");
    let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(names, ["cancel", "echo", "result", "status", "submit"]);

    let e = text(&call("echo", json!({"text": "ping"})).await);
    assert!(e.starts_with("ping | echo at "), "{e}");

    // submit -> status -> result on a scanned PDF, language detected.
    let doc = stem(&scanned);
    let sub = body(&call("submit", json!({"source": scanned, "dir": dir, "pages": "1-8"})).await);
    assert_eq!(sub["state"], "running", "{sub}");
    let second = call("submit", json!({"source": long, "dir": dir})).await;
    assert!(is_error(&second), "a second submit must be refused while one runs");

    let st = wait(doc.clone(), &["finished", "failed", "needs_lang"]).await;
    assert_eq!(st["state"], "finished", "{st}");
    assert_eq!(st["pages_recorded"], 8, "{st}");
    assert!(st["language"].is_string(), "language detected: {st}");

    let summary = body(&call("result", json!({"document": doc, "dir": dir})).await);
    assert!(summary.to_string().len() < 2500, "the summary stays small");
    assert_eq!(summary["pages_recorded"], 8);

    let win = body(&call("result", json!({"document": doc, "dir": dir, "from": 3, "to": 4})).await);
    let pages: Vec<u64> = win["pages"].as_array().unwrap().iter().filter_map(|p| p["page"].as_u64()).collect();
    assert_eq!(pages, [3, 4]);

    let hit = body(&call("result", json!({"document": doc, "dir": dir, "term": "the", "context": 1})).await);
    assert!(hit["matches"].as_u64().unwrap_or(0) > 0, "{hit}");
    assert!(hit["hits"][0]["page"].is_u64() && hit["hits"][0]["at"].is_string());

    // cancel keeps what was finished; the next submit continues from there.
    let doc2 = stem(&long);
    call("submit", json!({"source": long, "dir": dir, "lang": "eng"})).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let c = body(&call("cancel", json!({"document": doc2})).await);
    assert_eq!(c["cancelling"], true, "{c}");
    let st2 = wait(doc2.clone(), &["cancelled", "finished", "failed"]).await;
    assert_eq!(st2["state"], "cancelled", "{st2}");
    let before = st2["pages_recorded"].as_u64().unwrap();
    assert!(before > 0 && before < st2["pages"].as_u64().unwrap(), "{st2}");

    call("submit", json!({"source": long, "dir": dir, "lang": "eng"})).await;
    let st3 = wait(doc2, &["finished", "failed"]).await;
    assert_eq!(st3["state"], "finished", "{st3}");
    assert_eq!(st3["pages_recorded"], st3["pages"], "{st3}");

    // An unknown job is an error result, not a crash.
    assert!(is_error(&call("status", json!({"document": "does-not-exist", "dir": dir})).await));

    client.cancel().await.ok();
    std::fs::remove_dir_all(out).ok();
}
