# ocr-rust

**The text of a PDF, with page numbers.** The text layer where it is good, Tesseract OCR where it is
not — from one self-contained binary, or from one MCP call.

`ocr-rust` reads a PDF page by page. A page that carries a usable text layer is extracted as it is
(the program never reads with OCR what the PDF already says); a scanned page is rendered at 300 dpi
and read with Tesseract. The result is `txt`, `md` or `json`, always anchored to pages, so that an
answer can point at the page instead of talking about the text in the abstract.

```
$ ocr-rust book.pdf -f md -l por
book.md

$ ocr-rust book.pdf -f json -o - | jq '.[0].text'
```

Tesseract and Leptonica are compiled from source and linked statically; PDFium is loaded at run time
from `/usr/lib/ocr-rust/`. There is no Python and no external OCR program.

## Where this belongs: a specialised mini-harness

This is one of a small family of programs built for my own use: **specialised mini-harnesses**. Each
is a single program that puts a model on one repetitive, long-running job and gives an agent a
narrow, task-shaped way to ask for the result — `submit` → `status` → `result`, with the state on
disk. The reason for that shape is to take load off cloud models: whatever can be done on this
machine, by a **smaller model specialised for that one job**, is done here, and the cloud keeps only
what genuinely needs it. Here the model is Tesseract, run in this process from language data on this
disk, and nothing goes to the cloud; the rest of the shape — the page record, the resume, the
text-layer-before-OCR ladder — is what makes a local model usable in practice instead of a demo.

The three are sibling applications, built on the same pattern (one binary, the same MCP tools, state
on disk, a resumable record, a `.deb`, and the same exit codes: `0` done, `1` a person is needed,
`2` could not be done):

| Program | Job | The local model |
|---|---|---|
| [yt-transcribe](https://github.com/djairjr/yt-transcribe) | what a video says → timed transcript | Parakeet TDT on ONNX Runtime |
| [rustranslator](https://github.com/djairjr/rustranslator) | markdown translation, where a cloud model reviews only the residue | a local translation model |
| **ocr-rust** (this one) | what a PDF says → text with page numbers | Tesseract |

The output of this one is made to feed the translator: the `md` format carries `<!-- page N -->`
anchors as raw HTML, which rustranslator leaves untouched. Today the chain goes through a file,
because `rustranslator translate` takes a path and not standard input:

```bash
rustranslator translate "$(ocr-rust book.pdf -f md --output-dir ./out)"
```

## Install

```bash
sudo apt install ./ocr-rust_0.1.0_amd64.deb
```

The package recommends `tesseract-ocr-eng`, `tesseract-ocr-por` and `tesseract-ocr-script-latn`;
install the `tesseract-ocr-<code>` packages for the other languages you read. A PDF whose pages all
have a text layer needs no language data at all.

To build it yourself, see *Building*.

## Usage

```
ocr-rust <INPUT.pdf> [-f txt|md|json] [-o PATH|-] [--output-dir DIR] [-l LANG] [-j N]
         [--tessdata DIR] [--tessdata-best DIR] [--pdfium LIB]
         [--pages A-B] [--force] [--force-ocr] [--keep-headers] [--retry] [--inspect]
ocr-rust mcp [--transport stdio|http] [--address 127.0.0.1:9740]
```

- Writes the record (`<name>.pages.jsonl`, `<name>.task.json`) into `--output-dir`, then the output as
  `<output-dir>/<name>.<format>` and prints that path on standard output. With `-o -` the content goes
  to standard output and the progress to standard error.
- **Resumable.** Pages already in the record are skipped; `--force` does everything again.
- **Language.** One language per page, never a combination. In order: `-l`; the text layer; the
  document's own `/Lang` (if that language is installed); a quick OCR sample with Tesseract's `Latin`
  script model followed by language detection. If none of those is
  reliable the run **stops with a diagnosis and asks for `--lang`** — there is no default language.
- **`--tessdata-best`.** A page under 70 % confidence is read again with the `best` models and the
  better reading is kept.
- **`--retry`.** Reads again, at 400 dpi, the pages a previous run flagged for a person, in the same
  language (or the one `--lang` names), and keeps a new reading only where it is better. Combine with
  `--tessdata-best`.
- **`--inspect`.** Says, page by page, what the text layer holds and why a page would go to OCR.
- **Ctrl-C** stops after the page in progress and writes what was finished; a second one leaves at once.

| exit code | meaning |
|---|---|
| `0` | Done; nothing needs a person. |
| `1` | A person is needed: low-confidence pages, a cancelled run, or the language is pending. |
| `2` | The work could not be done. |

### Output

- `txt` — plain text, pages separated by a form feed.
- `md` — paragraphs (wrapped lines joined, hyphenation removed, running headers and footers dropped),
  with a `<!-- page N -->` comment at the start of each page.
- `json` — one object per page: `page`, `source` (`text` or `ocr`), `lang`, `lang_by`, `confidence`,
  `flags`, `text`.

### Is the text layer real text?

A text layer that is present is not necessarily usable: an old OCR pass, a broken font map or
letter-spaced typography yield text of the right length and the wrong content. Each page's layer is
checked for junk characters, letter spacing and vowel balance (no dictionary, so any language), and a
page that fails is read with OCR instead, with the reason in its `flags`. See `docs/design.md`.

## Configuration

Optional, `~/.config/ocr-rust/config.json` (or `$OCR_RUST_CONFIG`); an example is installed in
`/usr/share/doc/ocr-rust/config.example.json`. Keys: `tessdata`, `tessdata_best`, `pdfium`,
`output_dir`, `format`, `jobs`, `keep_headers`. Flags beat environment variables, which beat the file.
There is no language key: the language is decided or asked for, never defaulted. A malformed file or an
unknown key is an error.

## MCP server

`ocr-rust mcp` speaks the Model Context Protocol over stdio, or over Streamable HTTP with
`--transport http`. The user service installed by the package serves it on `127.0.0.1:9740`:

```bash
systemctl --user enable --now ocr-rust
```

| tool | what it does |
|---|---|
| `submit` | Starts a PDF in the background and returns at once. One job at a time; pages already recorded are never redone; `retry` reads the flagged ones again. |
| `status` | State, pages, pages recorded, pages that need a person, language — read from disk. |
| `result` | The text with page numbers: a summary; `term` with `context`; `from`/`to`; `flagged`; `full`. Answers are capped and say where to continue. |
| `cancel` | Stops between pages, keeping every finished page. |
| `echo` | The text and the instant of the call. |

`result` returns text, never a path: the agent needs the words to answer with.

## Building

```bash
bash scripts/build-release.sh     # inside a Debian trixie container; target-docker/
bash scripts/fetch-pdfium.sh      # pinned PDFium release, SHA-256 checked
bash packaging/build-deb.sh       # ocr-rust_0.1.0_amd64.deb
```

For development on the host: `cargo build --release`, and point at PDFium with `--pdfium` or
`OCR_RUST_PDFIUM`, and at the language data with `--tessdata` or `OCR_RUST_TESSDATA`.
`cargo test` runs the unit tests; `tests/mcp_stdio.rs` runs the MCP surface under a real client when
the PDFs and libraries it needs are named by environment variables (see its header).

## Credits

| What | Terms |
|---|---|
| [Tesseract](https://github.com/tesseract-ocr/tesseract) and its language data | Apache-2.0 |
| [Leptonica](http://www.leptonica.org/) | BSD-2-Clause style |
| [PDFium](https://pdfium.googlesource.com/pdfium/), [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) | BSD-3-Clause / Apache-2.0; packaging MIT |
| `tesseract-rs`, `pdfium-render`, `whatlang`, `clap`, `serde`, `tokio`, `axum` | MIT or Apache-2.0 |
| `rmcp` | Apache-2.0 |

The code here is MIT — see `LICENSE`.
