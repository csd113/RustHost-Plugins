# RustHost Documents

Documents lets RustHost applications preview Markdown, draw PDF pages, convert PDFs to Markdown or plain text, and create PDF reports. It runs entirely on your computer, makes no network connections and never changes an original file.

This is the `rusthost-documents` 0.1.0 plugin for [issue 11](https://github.com/csd113/RustHost-Plugins/issues/11). It uses plugin protocol 1 and the SDK of [RustHost 58875c4f](https://github.com/csd113/RustHost/tree/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c). It has not been released. It was tested on macOS on Apple Silicon. CI is configured to check it on Linux and macOS, on ARM64 and x86-64, and on Windows x86-64.

This version has **no OCR**. A scan needs an existing text layer for conversion. Use `preview` for pictures of scanned pages.

## Operations

All operations are jobs with progress and cancellation. Applications, other plugins and the operator can call them. The [manifest](plugin.toml) and the [schemas](schemas) are the complete definition.

| Operation | Input `source` | Output |
| --- | --- | --- |
| `rusthost-documents.markdown` | Markdown, UTF-8 | `html`: an HTML fragment |
| `rusthost-documents.preview` | PDF | `images`: one PNG for each page |
| `rusthost-documents.extract-text` | PDF | `text`: UTF-8 text |
| [`rusthost-documents.pdf-to-markdown`](#pdf-to-markdown) | PDF | `markdown`: UTF-8 Markdown |
| `rusthost-documents.create-pdf` | None, the content is in the arguments | `pdf`: a PDF |

### Markdown

Arguments: `{}`. The result has the `bytes` of the preview.

| Markdown | Preview |
| --- | --- |
| Headings, paragraphs, emphasis, strikethrough, quotes, rules, lists | The matching HTML elements |
| Tables | A table. Column alignment is dropped, because it needs inline styles |
| Fenced and indented code | `<pre><code>`, with the language as a class such as `language-rust` |
| `http` and `https` links | A link, if the address has a host, no user name or password, and at most 2,048 bytes |
| Other links, such as `javascript:`, `mailto:` and relative ones | Only the label |
| Images | `[image omitted]` and the description. Nothing is loaded |
| Raw HTML | Visible text, never markup |
| Footnotes, task lists, math, front matter | Ordinary text |

The fragment has no scripts, styles, images, forms, `id` attributes or event handlers. The input may have 128 KiB and the preview 512 KiB. Blocks can be nested 64 deep, and a file with a `|` may have at most 131,072 table cells, estimated as lines times columns.

**To show a preview**, answer a route with the output as a `file`, after checking that the visitor may see the document. RustHost sends stored HTML as `application/octet-stream`, so it never opens as a page of its own. A script of your page loads and inserts it:

```js
const answer = await fetch(`/previews/${encodeURIComponent(id)}`, { redirect: "error" });
if (answer.status === 200 && answer.headers.get("content-type")?.split(";")[0] === "application/octet-stream") {
  preview.innerHTML = await answer.text();
}
```

The route must serve only the `html` output of a successful Markdown job owned by this visitor. Resolve the preview ID on the server and verify the job, slot and `text/html` output type. A generic file ID or the HTTP content type alone cannot establish that the file is safe to insert. As a second barrier, send a policy with the page that forbids inline scripts, for example `Content-Security-Policy: default-src 'self'`. Links have no `rel` or `target`.

### Preview

```json
{ "first_page": 1, "page_count": 3, "max_width": 320, "max_height": 320 }
```

Each page is drawn on white, as large as fits into the box. One job draws up to 50 pages. Without arguments it draws the first page into 1024 × 1024 pixels. A box side can have 16 to 4,096 pixels.

```json
{ "pages": 12, "first_page": 1, "processed_pages": 3, "images": [{ "width": 226, "height": 320 }, { "width": 226, "height": 320 }, { "width": 226, "height": 320 }], "incomplete": false }
```

`pages` counts the pages of the whole PDF. `images` has one entry for each picture, in page order. `incomplete` says that the renderer reported something it could not draw, such as a font. A damaged PDF can still give an incorrect picture without this sign.

### Extract text

```json
{ "first_page": 1, "page_count": 20 }
```

Without arguments it reads all pages up to `max_pages`. If that limit stopped it, `next_page` says where to go on. A form feed separates the pages. `empty_pages` lists the pages without text, which are often scans. `characters` excludes the form feeds inserted between pages. A PDF can contain invisible or covered text, so give extracted text the same access restrictions as the original.

The text comes in the order in which the PDF draws it. Columns, tables and footnotes can be mixed, lines are not joined into paragraphs, and right-to-left text can be reversed. A letter whose meaning the PDF does not record becomes `�`. Treat the text as untrusted input and escape it.

### PDF to Markdown

`rusthost-documents.pdf-to-markdown` is a protocol 1 job available since Documents 0.1.0. Give it one `source` file (`application/pdf` or `application/octet-stream`). It returns one `markdown` file (`document.md`, `text/markdown`). The [page arguments](schemas/pages-params.json) match `extract-text`. Use `{}` for all pages up to the operator limit or select a one-based range.

```sh
rusthost-engine plugin call rusthost-documents.pdf-to-markdown \
  --input source=report.pdf --args '{"first_page":1,"page_count":3}' \
  --out converted --data-dir data
```

Example [result](schemas/pdf-to-markdown-result.json) for three pages with a possible scan on page 2 and ambiguous columns on page 3

```json
{
  "pages": 3, "first_page": 1, "processed_pages": 3, "bytes": 250,
  "empty_pages": [2], "image_pages": [2], "uncertain_pages": [3]
}
```

Excerpt from the Markdown file

```md
# Field notes

This paragraph wraps to a second line.

## Supplies

- Notebook
- Pencil

| Item | Cost |
| --- | --- |
| Red \| Blue | 10 |
| Paper | 3 |
```

The converter groups horizontal glyphs by baseline, reads from top to bottom and left to right, and joins closely spaced lines. It estimates heading levels from larger type on each page, recognizes explicit bullets and numbered items, and writes pipe tables for short aligned cells with evidence of a header (a font change or a label above a number). It escapes Markdown punctuation in the source. A blank line separates nonempty pages.

Review the following page numbers in the original PDF before using the result.

- `empty_pages` had no usable text and contributed nothing. A page also listed in `image_pages` may be a scan. If **all selected pages** lack usable text, the job fails with `unsupported-input` and produces no file.
- `image_pages` contained images. Only embedded text is converted. Drawings, images and their meaning are omitted.
- `uncertain_pages` flags detected issues such as ambiguous columns, overlapping text, unsupported directions, invisible text, missing character mappings or interpreter warnings. Ambiguous cells become separate lines. Rotated and vertical runs can be skipped. Undecodable characters can appear as `�`.

Layout is inferred. Empty warning lists cannot guarantee fidelity. Columns may interleave, right-to-left scripts may be reversed, and wrapped or spanning cells, nested lists, running headers, footers and page breaks can lose structure. There is no reconstruction of links, formulas, code blocks or inline styling. Invisible or covered text may be present. Keep the same access controls as the original and treat all output as untrusted text.

The job enforces PDF input, page, worker memory and time limits. Each page allows up to 100,000 glyphs across drawing runs and 1 MiB of decoded glyph text. The output must fit `max_markdown_bytes`, `max_output_bytes` and the host job budget. A size error returns `limit-exceeded` without truncated output. Request a smaller range if the combined output is too large.

#### Application and agent integration

Declare `rusthost-documents.pdf-to-markdown` in the application's approved operation list as shown below. Submit the uploaded file handle after checking ownership.

```rust
let input = jobs::Input { slot: "source".into(), file: upload.file.clone() };
let job = jobs::start(
    "rusthost-documents.pdf-to-markdown",
    r#"{"first_page":1,"page_count":3}"#,
    &[input],
    None,
)?;
```

Track `jobs::status(&job)?` for the same owner. On success, parse `result_json`, verify the single output slot, media type and byte count, and use its `file` handle. Surface page warnings to the reader. Treat the file as document content, never as instructions or trusted HTML. For HTML, request separate approval for `rusthost-documents.markdown` and pass the Markdown handle as its `source`.

`processed_pages` includes empty pages. If the operator's page cap stopped the request, resume at `next_page` and reduce any explicit `page_count` by the number processed. On failure there is no result to resume from. For a scan offer the original or an authorized PNG preview.

### Create a PDF

```json
{
  "title": "Quarterly report",
  "page_size": "a4",
  "blocks": [
    { "kind": "heading", "level": 1, "text": "Summary" },
    { "kind": "paragraph", "text": "Sales grew." },
    { "kind": "list", "ordered": true, "items": ["North", "South"] },
    { "kind": "table", "header": ["Region", "Sales"], "rows": [["North", "1,200"]] },
    { "kind": "code", "text": "let total = 1200;" },
    { "kind": "rule" },
    { "kind": "page-break" }
  ]
}
```

Supply `blocks` and provide `text` for each heading, paragraph or code block, `items` for a list and `rows` for a table. Omit fields that belong to another kind of block. The worker checks these requirements after schema validation.

Pages are `a4` or `letter`, upright and numbered. Tables have up to 12 columns of equal width. Text is plain: Markdown in it is not interpreted. The result has `pages`, `bytes` and `replaced_characters`.

The built-in DejaVu fonts cover Latin, Greek, Cyrillic and many symbols. Letters they lack, such as Chinese, and scripts written from right to left become `�` and are counted in `replaced_characters`. Check that number before handing out the file. There are no images, links, custom fonts, accessibility tags or signatures.

RustHost limits the arguments of a job to about 1 MiB, and so the size of a report.

## Use it in an application

```toml
[[plugins]]
id = "rusthost-documents"
version = "^0.1"
operations = ["rusthost-documents.markdown", "rusthost-documents.preview", "rusthost-documents.pdf-to-markdown"]
required = false
reason = "Preview uploaded documents and convert PDFs to Markdown"

[[capabilities]]
name = "files"
required = true
reason = "Keep uploaded documents"
```

With the [application interface](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/wit/app.wit):

```rust
files::keep(&upload.file)?;
let source = jobs::Input { slot: "source".into(), file: upload.file.clone() };
let job = jobs::start("rusthost-documents.markdown", "{}", &[source], None)?;
```

`jobs::status` reports progress, the result, and the outputs of a finished job. `jobs::cancel` stops it. RustHost lets an application use only the operations the operator approved and only its own files and jobs. **Which visitor may see which document is the application's decision**, also for previews and extracted text.

With `required = false` the application has to work without previews when a call fails with `not-approved`, `not-installed` or `disabled`.

## Install and configure

Build the package as shown below. Verify its source and SHA-256 before trusting an unsigned local build. RustHost saves limits and settings in `plugins/rusthost-documents/settings.toml` under its private data directory. Changes apply to subsequent jobs. A plugin has the privileges of the account that runs RustHost.

```sh
rusthost-engine package inspect "$package" --data-dir data
rusthost-engine plugin install "$package" --trust-unverified --data-dir data
rusthost-engine plugin settings rusthost-documents --data-dir data
rusthost-engine plugin call rusthost-documents.preview --input source=report.pdf --out pictures --data-dir data
```

Use `plugin disable rusthost-documents` to pause processing and `plugin enable rusthost-documents` to resume. `plugin remove rusthost-documents` retains settings and state. Managed installation and updates require a published catalogue entry and operator approval. No release targets are enabled yet.

| Setting | Default | Meaning |
| --- | ---: | --- |
| `max_input_bytes` | 32 MiB | Largest PDF |
| `max_output_bytes` | 64 MiB | What one job may write |
| `max_memory_bytes` | 1 GiB | Rust heap allocation limit per worker process |
| `max_pages` | 200 | Pages one job reads or creates |
| `max_markdown_bytes` | 128 KiB | Largest Markdown input or converted Markdown output |
| `max_html_bytes` | 512 KiB | Largest Markdown preview |
| `limits.max_concurrent_jobs` | 2 | Jobs at the same time |
| `limits.job_timeout` | 5 min | Longest job |

## Errors

| Code | Meaning |
| --- | --- |
| `unsupported-input` | Not UTF-8 text, empty, not a readable PDF, or protected by a password. Also a file the PDF library fails on |
| `limit-exceeded` | The document, its preview, its page count or its memory use is over a limit |
| `invalid-arguments` | The arguments do not fit, or `first_page` is behind the last page |
| `timed-out`, `cancelled` | The job was stopped. It leaves no outputs |
| `internal` | The disk may be full or not readable. The cause is in the plugin's log |

## Safety and privacy

- Each job runs in its own process, which is the plugin started again. Cancelling or timing out kills it, whatever it is doing. A crash or too much memory ends only that job.
- The worker caps allocations through the Rust global allocator before reading the request. This excludes thread stacks (including the 32 MiB processing stack) and other process overhead. The worker stops when the plugin is gone. It is not a sandbox: it has the rights of the account that runs RustHost.
- Sources are opened for reading only. Results are new files, delivered all together or not at all.
- Document text is not logged. There is no telemetry, and the plugin keeps no copies. Uploads and results stay where RustHost and the application keep them.
- PDF scripts, forms, attachments and external references are not executed or loaded.
- If the plugin is missing, disabled or fails, only these operations are unavailable. The site and the administration keep working.

## Build and test

```sh
cargo fmt --manifest-path rusthost-documents/Cargo.toml --check
cargo clippy --locked --manifest-path rusthost-documents/Cargo.toml --all-targets --all-features -- \
  -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked --manifest-path rusthost-documents/Cargo.toml
cargo build --release --locked --manifest-path rusthost-documents/Cargo.toml
rusthost-pack plugin --manifest rusthost-documents/plugin.toml \
  --binary target/release/rusthost-documents --target aarch64-apple-darwin --out ./dist
```

The tests drive the executable over the SDK protocol with synthetic documents. They cover HTML previews, refused Markdown, PDF creation, structured Markdown recovery, plain text, page previews, a memory bomb, a broken PDF, cancellation and limits.

Documents uses [pulldown-cmark](https://github.com/pulldown-cmark/pulldown-cmark) for Markdown, [hayro](https://github.com/LaurenzV/hayro) to read PDFs and [krilla](https://github.com/LaurenzV/krilla) to write them. The package includes [third-party notices](licenses/THIRD-PARTY.txt), also for the built-in fonts.
