//! ocr-rust: the text of a PDF, with page numbers. The text layer where it is good, OCR where it
//! is not. See docs/design.md.

mod clean;
mod config;
mod emit;
mod lang;
mod mcp;
mod ocr;
mod paths;
mod pdf;
mod quality;
mod record;
mod run;

use clap::Parser;
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Parser)]
#[command(
    version,
    about = "PDF to text: the text layer first, Tesseract OCR for the pages that need it",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// The PDF.
    input: Option<PathBuf>,

    /// Output format.
    #[arg(short, long, value_enum)]
    format: Option<emit::Format>,

    /// Where to write the result: a path, or `-` for standard output.
    /// Default: <output-dir>/<name>.<format>, and its path is printed on standard output.
    #[arg(short, long)]
    output: Option<String>,

    /// Where the record (<name>.pages.jsonl, <name>.task.json) and the default output go.
    #[arg(long)]
    output_dir: Option<PathBuf>,

    /// Language of the scanned pages, as Tesseract names it (por, eng, spa...). When omitted it is
    /// detected; when detection is not reliable the run stops and asks for this option.
    #[arg(short, long)]
    lang: Option<String>,

    /// Directory with the *.traineddata files.
    #[arg(long)]
    tessdata: Option<PathBuf>,

    /// Directory with the `best` models: a page below the confidence floor is read again with them.
    #[arg(long)]
    tessdata_best: Option<PathBuf>,

    /// Path of libpdfium.so.
    #[arg(long)]
    pdfium: Option<PathBuf>,

    /// Ignore the record and do every page again.
    #[arg(long)]
    force: bool,

    /// OCR every page, even those with a good text layer.
    #[arg(long)]
    force_ocr: bool,

    /// Keep running headers and footers in the output.
    #[arg(long)]
    keep_headers: bool,

    /// Only report, page by page, what the text layer holds and whether it is good enough; do no OCR
    /// and write nothing.
    #[arg(long)]
    inspect: bool,

    /// Read again the pages flagged as needing a person (low confidence or junk): at 400 dpi, with the
    /// `best` models when given, keeping a new reading only where it is better. Use --lang if the
    /// language was the problem.
    #[arg(long)]
    retry: bool,

    /// OCR workers (default: half of the hardware threads).
    #[arg(short, long)]
    jobs: Option<usize>,

    /// Only these pages: `12` or `10-20`.
    #[arg(long, value_parser = parse_pages)]
    pages: Option<(u32, u32)>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Serve the tools `submit`, `status`, `result`, `cancel` and `echo` over MCP.
    Mcp {
        /// `stdio` (the client spawns the process) or `http` (a service, for systemd).
        #[arg(long, default_value = "stdio")]
        transport: String,
        /// Address for the http transport.
        #[arg(long, default_value = "127.0.0.1:9740")]
        address: String,
    },
}

fn parse_pages(s: &str) -> Result<(u32, u32), String> {
    let num = |t: &str| t.trim().parse::<u32>().map_err(|_| format!("`{t}` is not a page number"));
    match s.split_once('-') {
        Some((a, b)) => Ok((num(a)?, num(b)?)),
        None => num(s).map(|n| (n, n)),
    }
}

fn main() -> ExitCode {
    // A closed pipe (`| head`) ends the program quietly, as with any Unix tool, instead of a panic.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    let cfg = match config::get() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: configuration: {e}");
            return ExitCode::from(2);
        }
    };

    if let Some(Command::Mcp { transport, address }) = &cli.command {
        return match mcp::serve(transport, address) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        };
    }

    // The first Ctrl-C asks for a stop, honoured between pages so nothing half-done is recorded;
    // the second leaves at once.
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let _ = ctrlc::set_handler(move || {
        if c.swap(true, Ordering::Relaxed) {
            std::process::exit(2);
        }
        eprintln!("stopping after the page in progress (Ctrl-C again to leave now)");
    });

    let opts = run::Options {
        input: cli.input.expect("clap requires the input when there is no subcommand"),
        format: cli.format.or(cfg.format_value().ok().flatten()).unwrap_or(emit::Format::Txt),
        output: cli.output,
        output_dir: cli.output_dir.or_else(|| cfg.output_dir.clone()).unwrap_or_else(|| PathBuf::from(".")),
        lang: cli.lang,
        tessdata: cli.tessdata,
        tessdata_best: cli.tessdata_best,
        pdfium: cli.pdfium,
        force: cli.force,
        force_ocr: cli.force_ocr,
        keep_headers: cli.keep_headers || cfg.keep_headers.unwrap_or(false),
        retry: cli.retry,
        pages: cli.pages,
        inspect: cli.inspect,
        jobs: cli.jobs,
    };
    match run::run(&opts, &cancel) {
        Ok(report) => {
            if let Some(body) = &report.stdout {
                print!("{body}");
            }
            if let Some(file) = &report.file {
                println!("{}", file.display());
            }
            ExitCode::from(report.code as u8)
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
