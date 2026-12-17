# ocr-rust — design

A specialised mini-harness for PDFs: **text layer first, OCR only where the page needs it**,
one self-contained binary, a task-shaped MCP surface (`submit` → `status` → `result`), state on disk.
Same family as [yt-transcribe](https://github.com/djairjr/yt-transcribe) and
[rustranslator](https://github.com/djairjr/rustranslator).

Purpose: give an agent (and a human) the text of a PDF, with page numbers, so that an answer can point
at the page instead of talking about the text in the abstract. Target use: books and papers for
graduate research.

Non-goals: handwriting; forms; tables and mathematics as structure; layout reconstruction.

## Evidence (measured 2026-12-17, throwaway spike, not committed)

Tesseract 5.5.0, 300 dpi, one thread, 15 pages from 5 scanned PDFs of the owner's library:

| | fast | best |
|---|---|---|
| time per page | 0.3 – 2.9 s | 0.6 – 6.0 s |
| mean word confidence, body text | 89 – 95 % | 90 – 95 % |
| mean word confidence, poor page | 71 % | 84 % |

- `best` is ~2–2.5x slower and no better on body text; it helps on poor pages.
  → default `fast`; retry low-confidence pages with `best`.
- Diagrams and dotted indexes produce junk tokens; low confidence flags them.
- Language: a `Latin`-script pass (~2 s, once per document) followed by `whatlang` identified the
  language correctly on 7 of 7 pages (por, spa, eng), including a 366-character page.
- A sample of 40 PDFs of the library: 37 had a text layer. Scanned books are the minority.
- Not measured: accuracy against ground truth; parallel speed-up; static build.

## Pipeline

```
A. INSPECT   per page: has a usable text layer? (character count, not just "has fonts")
B. TEXT      text layer present  -> extract, source = "text"
C. OCR       otherwise           -> render 300 dpi gray, Tesseract, source = "ocr"
D. CLEAN     de-hyphenate, reflow lines into paragraphs, drop running headers/footers
E. RECORD    one JSON line per page, appended as the work happens (resumable)
F. EMIT      txt | md | json, from the record
```

The record is the source of truth; the output files are derived from it (as in yt-transcribe).

## Language

One language per page, never a combination. Decision chain, first that decides wins:

1. the caller (`--lang` / `lang` parameter);
2. the text layer, when there is one (`whatlang`; 3+ agreeing pages): a measurement of the content;
3. the document's own `/Lang` (catalog entry, read with `lopdf`, mapped to Tesseract codes by its
   primary subtag), used only when that language's model is installed. It is a claim, not a
   measurement, so it ranks below the text layer; it is recorded as `lang_by: metadata`. XMP
   `dc:language` is not read. Caveat: a producer that stamps a default (`en-US`) on a document in
   another language would be believed; `--lang` overrules it;
4. a quick `Latin`-script OCR pass over a sample, then `whatlang`;
5. **no reliable decision: stop.** Print a diagnosis (what each step found, with confidence, the
   sampled text, the installed languages) and ask the user to pass `--lang`. There is **no default
   language**. The pending decision is kept in the task record, so the run continues from there.

The language and the step that decided it are recorded on every page.

## Output

Formats: `txt`, `md`, `json`. `--format` chooses, `-o <path>` chooses the destination, `-o -`
writes to standard output so the result can be piped into other programs.

- `txt`: plain text, pages separated by a form feed, no markup.
- `md`: reflowed paragraphs separated by blank lines, one `<!-- page N -->` comment per page.
  The comments are raw HTML, which rustranslator leaves untouched, so page anchors survive translation.
  Wrapped lines are joined and hyphenation removed, because rustranslator translates per paragraph.
- `json`: one object per page: `page`, `source`, `lang`, `lang_decided_by`, `confidence`,
  `flags`, `text`.

Chaining with rustranslator: `rustranslator translate` accepts only a file path today (no stdin), so
`ocr-rust` writes the file and prints its path on standard output:

    rustranslator translate "$(ocr-rust book.pdf --format md --output ./out)"

Reading `-` on the rustranslator side is a change to that project and is the owner's decision.

## Residue

A page is flagged for a person when its mean confidence is low, when junk tokens dominate, or when
the language was uncertain. `result` returns the flagged pages first. A flagged page is retried once
with the `best` model before it is reported, and a later run can try again with `--retry`.

## Exit codes (same meaning across the family)

| code | meaning |
|---|---|
| 0 | done, nothing needs a person |
| 1 | something needs a person: cancelled, flagged pages, or the language decision is pending |
| 2 | the work could not be done |

## MCP surface

`submit`, `status`, `result` (summary; by `term` with context; by page range; `full`), `cancel`,
`echo`. Every hit carries its page number. `result` returns text, never a path.

## Build and packaging

- Tesseract and Leptonica are compiled from source and linked statically (`tesseract-rs`,
  feature `build-tesseract`). The build downloads their sources, so it needs network.
- Build in a Docker container on the x86_64 host; deliver a `.deb`. Language data is not in the
  binary: looked up in `--tessdata`, `$OCR_RUST_TESSDATA`, the config file, `/usr/share/tessdata`,
  `~/.local/share/ocr-rust/tessdata`.
- PDF rendering and text layer: `pdfium-render` (MIT or Apache-2.0). `mupdf` is AGPL-3.0 and is not
  used, so the code can stay MIT.

### Build validation (2026-12-17)

`tesseract-rs` 0.6.1 with `build-tesseract` builds on rustc 1.99 / cmake 4.3 / clang, cold, in ~57 s.
`examples/ocr_page.rs` links Tesseract and Leptonica statically: `ldd` shows only libstdc++, libm,
libgcc_s and libc (4.9 MB binary). On three pages already measured with the Tesseract CLI it gives the
same text and the same confidence (88 / 94 / 94 %), 0.5 – 0.9 s per page.

Pitfalls found while doing it:

- **Set the page segmentation mode explicitly** (`PSM_AUTO`). The crate's default is not the CLI's:
  without it the first line of a page came out as junk and confidence dropped 5–10 points.
- `set_source_resolution` must be called **after** `set_image`, or Tesseract warns and ignores it.
- `mean_text_conf` is a per-text average; it is close to, but not identical with, a word-level
  average taken from TSV output. Pick one and record which.

### PDFium (2026-12-17)

PDFium is loaded **at run time** from `libpdfium.so` (`Pdfium::bind_to_library`), not linked statically.
Reason: the only prebuilt PDFium that exists (bblanchon/pdfium-binaries, release `chromium/8206`, PDFium
161.0.8206.0) is a shared library (3.9 MB); a static `libpdfium.a` would have to be built from the
PDFium sources. It is the same arrangement as `onnxruntime.dll` in yt-transcribe's Windows build.

- `scripts/fetch-pdfium.sh` downloads the pinned release and checks its SHA-256
  (`d9a0530e…1f38d89`) into `third_party/pdfium/` (git-ignored).
- Lookup order for the library (to implement): `--pdfium`, `$OCR_RUST_PDFIUM`, the config file, the
  directory of the executable, `/usr/lib/ocr-rust/`, `~/.local/share/ocr-rust/`. The `.deb` installs
  it at `/usr/lib/ocr-rust/libpdfium.so`.
- License: PDFium is BSD-3-Clause (Apache-2.0 for parts); the packaging is MIT. The component
  license texts ship in `third_party/pdfium/licenses/` and must go into the `.deb`
  (`/usr/share/doc/ocr-rust/`).
- `pdfium-render`'s default `thread_safe` feature serialises calls into PDFium. That is fine:
  rendering is the cheap step (below), so render serially and OCR in parallel.

Measured with `examples/pdf_probe.rs` (pdfium-render 0.9.7) on the six test PDFs:

| step | cost |
|---|---|
| text-layer census of a whole document (22–53 pages) | 0.00 – 0.05 s |
| render one page at 300 dpi, gray | 0.07 – 0.21 s |
| OCR of that page (Tesseract, fast) | 0.56 – 0.96 s |

The census classified all five scanned books as 0 pages with a text layer and the one digital book
(22 pages) as 22 of 22. The threshold used was 50 non-whitespace characters per page.
Rendered through PDFium, the Portuguese and Spanish pages gave the same text and confidence
(94 % / 86 – 88 %) as the pages rendered with `pdftoppm`.

### Is the text layer real text? (`src/quality.rs`)

A text layer that is present is not necessarily usable (an old OCR pass, a broken font map, letter-spaced
typography), and a length check passes all of those. The check looks for the fingerprints of broken
extraction, with no dictionary, so it works in any language:

| check | rejects when | why |
|---|---|---|
| length | fewer than 50 non-blank characters (`short`) | no layer worth the name; the page goes to OCR |
| junk | more than 12 % scattered replacement / private-use / control characters (`junk_chars`) | font map is broken |
| letter spacing | more than 35 % of the tokens inside runs of 3+ one-letter tokens of 3+ different letters (`letter_spaced`) | `R U S T A C E A N S` |
| vowel balance | vowels / letters outside 0.22 – 0.65 on 30+ real words of Latin script (`vowel_ratio`) | consonant soup, shifted encodings |

Before judging, the text is prepared: the symbol-font bullet (U+F0B7) becomes `•`; a run of 3+ identical
junk characters is a dot leader (a table-of-contents line whose dots lost their mapping) and becomes a
space; the remaining junk characters are dropped and counted (`symbols_dropped:N` on the page, as
information). A page the layer cannot serve goes to OCR and says why (`text_layer_rejected:<reason>`).

Audit on 27 PDFs of the owner's library (about 7,500 pages; books and papers in Portuguese and English,
code, mathematics, tables). The first version (junk > 2 %, single letters > 35 %) had two false-positive
families, both fixed above:

- **mathematics** (a book with symbols in the private-use area on 2 – 9.5 % of the glyphs, around good
  prose) was rejected on 68 pages → the junk limit is 12 %, and the symbols are dropped, not the page;
- **tables of variables and of marks** (`a, c  3, 3`, `x x x x`) were taken for letter-spaced text →
  the rule counts runs of different letters, not single letters.

After the fixes, 4 pages of 7,500 were rejected for a reason other than `short`, all of them title or
cover pages with stylised spacing, which OCR reads better anyway. The `short` pages (blank, page number
only, full-page images) go to OCR: about 1 per 30 pages, 0.3 – 1 s each.

What this does **not** show: no real PDF with a garbled text layer turned up in the sample, so the
rejection of broken layers is verified on synthetic cases only (replacement characters, shifted
encoding, consonant soup, letter spacing; `cargo test`). `--inspect` prints the numbers per page so a
doubtful document can be judged, and `--force-ocr` bypasses the layer.

## CLI (implemented)

```
ocr-rust <INPUT.pdf> [-f txt|md|json] [-o PATH|-] [--output-dir DIR] [-l LANG]
         [--tessdata DIR] [--tessdata-best DIR] [--pdfium LIB]
         [--pages A-B] [--force] [--force-ocr] [--keep-headers] [--retry] [--inspect] [-j N]
```

- Writes `<name>.pages.jsonl` (the record) and `<name>.task.json` into `--output-dir`, then the output
  as `<output-dir>/<name>.<format>` and prints that path on standard output. With `-o -` the content goes
  to standard output instead and all progress to standard error.
- Resumable: pages already in the record are skipped (`--force` redoes everything). A second run over a
  finished document takes 4 ms.
- Language: `-l`, else the text layer (3+ agreeing pages), else a `Latin`-script OCR sample then
  `whatlang`; otherwise exit 1 with a diagnosis (what each step found, the text read, the installed
  languages) and no OCR done. Measured: `por` and `spa` detected correctly on scanned books with no flag.
- `--retry`: reads again the pages the record flags as needing a person, at 400 dpi instead of 300
  (and with the `best` models when given), in the language the record already used (`--lang` overrules
  it, for when the language was the problem). A new reading replaces the old one only if its mean
  confidence is higher; otherwise the record is untouched and the page stays flagged. Measured on the
  scanned book: page 1 59 % → 74 % at 400 dpi alone (no longer flagged); page 3 56 % stayed 56 % at
  400 dpi (kept), then 56 % → 65 % with `--tessdata-best` (still flagged). Pages recorded as fine are
  never touched, so a second `--retry` over a clean document does nothing.
- `--tessdata-best`: a page under 70 % confidence is read again with the `best` model and the better
  reading kept (`retried_best`); a page that stays under 70 % is flagged `low_conf`.
- First Ctrl-C stops after the page in progress and writes what was finished; the second leaves at once.
- Exit codes: 0 done; 1 a person is needed (`low_conf`, `ocr_junk:*`, cancelled, or language pending);
  2 could not be done.

Measured end to end (this machine, one thread, `fast` models): a 22-page digital PDF in 0.035 s; a
29-page scanned book in Portuguese, language detected, in 32 s (1.1 s per page, mean confidence 94 %;
its cover and index were flagged `low_conf` at 59 % and 56 %, as they should be).

## Parallel OCR (implemented)

PDFium is not shared between threads (and `pdfium-render`'s `thread_safe` feature serialises it); a
Tesseract instance is independent. So the main thread renders and N workers read, each with its own
engine, through a bounded channel (`-j/--jobs`, default half the hardware threads). Records are
appended in completion order and sorted on output: the result is identical for any worker count
(same md5 for 1, 3, 6 and 8 workers). Measured on 12 threads, `fast` models:

| document | 1 worker | 3 | 6 | 8 |
|---|---|---|---|---|
| 53 pages | 36.1 s | 13.0 s | 8.5 s | 7.7 s |
| 29 pages | 23.3 s | 9.3 s | 7.0 s | 6.9 s |

It stops scaling near 6: the 12 "cores" are 6 physical cores with SMT, and the single rendering
thread is next in line.

## MCP server (implemented)

`ocr-rust mcp [--transport stdio|http] [--address 127.0.0.1:9740]`: the same binary. Over stdio,
standard output is the protocol, so nothing prints to it; `run::run` returns a report instead of
printing. Tools:

| tool | what it does |
|---|---|
| `echo` | the text and the instant of the call |
| `submit` | `source`, optional `lang`, `dir`, `force`, `force_ocr`, `pages`; starts in the background, returns at once; one job at a time |
| `status` | state, pages, pages recorded, pages needing a person, language, diagnosis; read from disk, plus `running` from memory |
| `result` | no arguments: a summary under 1 KB; `term`+`context`; `from`/`to`; `flagged`; `full`. Every hit has `page` and `at: "p. 12"`; answers are capped at 40,000 characters with `next_from` |
| `cancel` | stops between pages, keeping every finished page |

The record lives in `--dir`, default `$OCR_RUST_OUTPUT`, else `~/.local/share/ocr-rust/jobs`. A job
that fails leaves `state: failed` and the reason in `diagnosis`, because nobody sees an exit code.

`tests/mcp_stdio.rs` runs the whole surface under rmcp's own client (Rust, over stdio) against the
built binary: tools/list, echo, submit → status → result (summary, window, term), a second submit
refused, cancel keeping its pages, resume finishing the job, an unknown job returning an error. It runs
only when the PDFs, PDFium and language data are named by environment variables (see its header).
The HTTP transport was checked with an `initialize` request.

Found by that test, not by reading: `pdfium-render` allows one binding per process, so a server that
opens a second document failed with `PdfiumLibraryBindingsAlreadyInitialized`. The library is now
bound once, on first use, and kept for the life of the process.

## Configuration file (implemented)

`$OCR_RUST_CONFIG`, else `$XDG_CONFIG_HOME/ocr-rust/config.json`, else `~/.config/ocr-rust/config.json`.
Keys: `tessdata`, `tessdata_best`, `pdfium`, `output_dir`, `format`, `jobs`, `keep_headers`; all
optional (example: `packaging/config.example.json`, installed under `/usr/share/doc/ocr-rust/`).
Precedence: flag, environment variable, file, built-in default. A missing file is normal; a file that
does not parse, a key the program does not know, `jobs: 0` or an unknown `format` stops the program
with exit 2 (a misspelt key that silently did nothing would be worse). There is no `lang` key on
purpose: a configured default language is the default language the chain forbids. The MCP server
reads the same file (`output_dir` is the default job directory, after `$OCR_RUST_OUTPUT`).

Not done yet: nothing from the original plan. Open by choice, not by omission: `rustranslator`
reading standard input (a change in another repository, the author's decision), and XMP
`dc:language`.

## Packaging (implemented)

`scripts/build-release.sh` builds inside `rust:1.99-trixie` (`packaging/Dockerfile`) into
`target-docker/`; the binary links only libstdc++, libm, libgcc_s and libc, so it runs on Debian
trixie and newer. `packaging/build-deb.sh` reads the architecture from the binary's ELF header
(`LC_ALL=C`: with a localised `readelf` the match silently fails), refuses a README that cites another
version, and installs the binary, PDFium (`/usr/lib/ocr-rust/`), a user systemd unit, the licences
(including PDFium's component licences) and `design.md`. Language data is not bundled: the package
recommends `tesseract-ocr-eng`, `-por` and `-script-latn`.

Checked on a clean `debian:trixie` container with no Rust and no Tesseract: `apt install ./ocr-rust_0.1.0_amd64.deb`,
then with the three Recommends from apt and no environment variables, a digital PDF (22 pages, 19 ms),
a scanned Portuguese PDF with automatic language detection (OCR, pages 1 and 3 flagged as before), and
the MCP `initialize` over stdio answering `serverInfo: ocr-rust 0.1.0`. The user service was not
started under systemd (the container has none). The target is the x86_64 laptop; the Radxa board is only a
source of test PDFs and does not run this program.
