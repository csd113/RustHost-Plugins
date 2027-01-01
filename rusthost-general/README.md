# rusthost-general

General provides bounded, in-memory operations for RustHost apps. All operations below belong to the initial **0.1.0** library for [issue #25](https://github.com/csd113/RustHost-Plugins/issues/25). The Rust library builds for `wasm32-wasip2`. There is no native plugin, external command, network access, ambient file access, persistent state, telemetry or operator setting.

## Installation status

**No RustHost version can install this library as a plugin yet.** At the repository SDK pin [58875c4](https://github.com/csd113/RustHost/tree/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c) and engine alpha [24125b3](https://github.com/csd113/RustHost/tree/24125b3febeba8637e3d052038a05e070b2e2557), the [plugin SDK](https://github.com/csd113/RustHost/blob/24125b3febeba8637e3d052038a05e070b2e2557/crates/rusthost-plugin/README.md) requires a process. The [package reader](https://github.com/csd113/RustHost/blob/24125b3febeba8637e3d052038a05e070b2e2557/crates/rusthost-package/src/target.rs) checks native executable headers. The [WIT worlds](https://github.com/csd113/RustHost/blob/24125b3febeba8637e3d052038a05e070b2e2557/wit/app.wit) are for applications.

The engine must define the plugin world, portable package target, validation and loader, including grants, cancellation, execution limits, file slots and secure entropy. Until then there is no plugin manifest, install command, portable `.rhp`, checksum or successful RHA call. Never install a test component or the library as a plugin. The [Playground](https://github.com/csd113/RustHost-Apps/tree/main/apps/playground) lives in RustHost-Apps and does not register General yet.

## Calling convention and permissions

For development, `rusthost_general::request(operation, args_json)` returns a JSON string or a typed `Error`. The following examples show the **intended** calls using the existing app API. The engine must first support the provider. Declare just the IDs the app uses, obtain operator approval and handle unavailable operations.

```toml
[[plugins]]
id = "rusthost-general"
version = "^0.1"
operations = ["rusthost-general.text-count"]
required = false
reason = "Count words and characters in the submitted text"
```

```rust
let result = jobs::call("rusthost-general.text-count", r#"{"text":"Hi 🦀"}"#);
// On success, parse the JSON string. On failure, handle the host's error code.
```

Each request table row gives both arguments to `jobs::call`. Send the second argument as UTF-8 JSON text. All requests require approval for that exact operation. The random group also requires secure host randomness. No request reads a file. The file operations below require explicit input and output grants.

- Up to 64 KiB of arguments and 512 KiB of serialized output per request. Send a JSON object with the named fields. Unknown fields, wrong types and malformed input fail. Use unique object keys. Nested JSON maps follow Serde's last-value behavior on duplicates.
- The library reports `UnknownOperation`, `Invalid(message)`, `Limit` or `EntropyUnavailable`. A valid schema with a nonmatching instance returns an ordinary validation result. Host error mapping awaits the component contract.
- With General absent, the Apple Silicon engine 2.0.0-alpha.1 CLI returned `not-installed`. Approving a test app with the optional declaration above omitted the unavailable grant. Its `jobs.call` returned `not-approved`, which the app mapped to HTTP 503. Treat that code as a missing grant, never as proof that a plugin is installed.

## Validation and tabular data

| Operation | JSON argument example | Result |
| --- | --- | --- |
| `rusthost-general.validate` | `{"schema":{"type":"object","required":["id"],"properties":{"id":{"type":"integer"}}},"instance":{"id":"a"}}` | `valid`, `errors` and `truncated`. Each error has `path`, `schema_path` (JSON Pointers), `keyword` and masked `message`. |
| `rusthost-general.table-parse` | `{"format":"csv","text":"id,name\n01,Ada\n"}` | `{"columns":["id","name"],"rows":[{"id":"01","name":"Ada"}]}` |
| `rusthost-general.table-write` | `{"format":"tsv","columns":["id","name"],"rows":[{"id":"01","name":"Ada"}]}` | `{"text":"id\tname\n01\tAda\n"}` |

Validation uses the `jsonschema` Draft 2020-12 validator. Supported schemas are booleans or objects with `type`, `enum`, `const`, `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `minLength`, `maxLength`, `minItems`, `maxItems`, `minProperties`, `maxProperties`, `required`, `properties`, `additionalProperties` and `items`. Other keywords, including references and patterns, fail. File and HTTP resolution are disabled. Limits are 8 KiB of compact schema, 16 errors and 8,192 nodes at depth 16 per tree. Paths and messages may include field names. Keep them private.

CSV and TSV use UTF-8, an optional leading BOM on input, string values and a required header. Double a quote inside a double-quoted field. Quoted separators and newlines are preserved. The reader accepts CR, LF or CRLF and skips blank lines. The writer uses LF and quotes as needed. Formulas remain ordinary text and may require escaping before spreadsheet import. Reject unbalanced quotes, empty or repeated headers, unequal row widths and missing or extra columns. Limits are 64 columns, 128 bytes per header, 1,024 data rows and 8,192 cells. Repeated header names in the resulting records also count toward output limits.

## QR codes and text

| Operation | JSON argument example | Result |
| --- | --- | --- |
| `rusthost-general.qr` | `{"text":"hello","format":"svg","level":"M","scale":4}` | `svg` contains standalone SVG. With `"format":"png"`, `base64` contains a grayscale PNG. |
| `rusthost-general.text-count` | `{"text":"Hi 🦀"}` | `{"bytes":7,"characters":4,"words":2}` |
| `rusthost-general.text-case` | `{"text":"Straße","case":"upper"}` | `{"text":"STRASSE"}` |
| `rusthost-general.text-slug` | `{"text":"Rust & WASM"}` | `{"text":"rust-wasm"}` |
| `rusthost-general.text-normalize` | `{"text":"e\u0301","form":"NFC"}` | `{"text":"é"}` |
| `rusthost-general.text-replace` | `{"text":"a.b.","find":".","replacement":"!"}` | `{"text":"a!b!"}` |
| `rusthost-general.text-clean` | `{"text":"  one\ntwo "}` | `{"text":"one two"}` |

QR input is 1–1,024 UTF-8 bytes. Correction levels are L, M (default), Q and H. Scale is 1–8 pixels per module (default 4), with a four-module quiet zone. Capacity or output overflow fails.

Characters count Unicode scalar values. Words split on Unicode whitespace. Cleanup trims and collapses those runs to ASCII spaces. Case conversion is locale-independent `upper` or `lower`. Slugs use NFKC, lowercase and Unicode alphanumeric runs joined by hyphens. Normalization accepts NFC, NFD, NFKC and NFKD. Replacement is literal, case-sensitive and non-overlapping. Empty searches fail and expansion is checked before allocation.

## Computation

| Operation | JSON argument example | Result |
| --- | --- | --- |
| `rusthost-general.calculate` | `{"op":"divide","left":9,"right":2}` | `{"value":4.5}` |
| `rusthost-general.convert-unit` | `{"from":"mi","to":"km","value":1}` | `{"value":1.609344}` |
| `rusthost-general.statistics` | `{"values":[4,1,3,2],"method":"sample","percentiles":[75,0]}` | `count`, `sum`, `mean`, `median`, `min`, `max`, `variance`, `stddev` and `percentiles` in request order (here `[3.25,1.0]`). |

Numbers use finite IEEE 754 binary64 with no decimal rounding step. Overflow or non-finite input fails. Arithmetic supports `add`, `subtract`, `multiply`, `divide` and `remainder` (truncating quotient). Zero divisors fail. There is no expression evaluation.

Use two units from the same row. Names are case-sensitive. Incompatible dimensions, unknown units and temperatures below absolute zero fail. Conversion near absolute zero tolerates rounding up to 10⁻¹² K.

| Dimension | Units |
| --- | --- |
| Temperature | `c f k` (Celsius, Fahrenheit, kelvin) |
| Length | `mm cm m km in ft yd mi` |
| Mass | `mg g kg oz lb` (avoirdupois) |
| Volume | `ml l m3 galus` (US liquid gallon) |
| Area | `cm2 m2 km2 ft2 ha acre` |
| Pressure | `pa kpa bar atm psi` |
| Speed | `mps kph mph` |
| Time | `ms s min h` |

Statistics accept 1–4,096 observations. The default `population` divides squared deviations by n. `sample` requires at least two observations and divides by n − 1. Standard deviation is the square root of variance. Supply up to 101 integer percentiles from 0 through 100 (default none). Interpolate linearly at zero-based sorted rank (n − 1) × p / 100. Median uses p = 50.

## Formats, dates and durations

| Operation | JSON argument example | Result |
| --- | --- | --- |
| `rusthost-general.format-parse` | `{"format":"yaml","text":"enabled: true\n"}` | `{"value":{"enabled":true}}` |
| `rusthost-general.format-write` | `{"format":"toml","value":{"enabled":true}}` | `{"text":"enabled = true\n"}` |
| `rusthost-general.date-format` | `{"value":"2024-03-01T00:15:00+01:00","offset_minutes":0}` | `{"timestamp":"2024-02-29T23:15:00Z","unix_seconds":1709248500}` |
| `rusthost-general.date-difference` | `{"start":"2024-02-28","end":"2024-03-01"}` | `{"days":2}` |

Both format operations accept `yaml` or `toml`. Convert through the returned JSON value. Limit trees to 8,192 nodes and depth 16, and emitted documents to 64 KiB. Use string keys, JSON-compatible integers and finite binary64 fractions. Numeric parsing can round. Quote exact decimal values and large identifiers. Key order, comments, textual number spelling and layout are discarded. The writer reads its own result back and rejects changes to the JSON value.

- YAML uses a single document with Serde Saphyr scalar rules. Keys deserialize as strings. Anchors, aliases, merges, duplicate keys, unsupported tags and non-finite numbers fail. No include resolver or property expansion is enabled.
- TOML requires a table root. Nulls, unsupported numbers and typed dates or times cannot round-trip. Use quoted date strings instead.

Use strict `YYYY-MM-DD` dates or RFC 3339 timestamps with T, an explicit offset and at most nine fractional digits. Calendar formatting returns `date` and English `weekday` (e.g. `Thu`), and rejects offsets. Timestamps default to UTC or use a fixed offset from −1,439 through 1,439 minutes. Unix seconds are floored. Differences are end minus start. Two timestamps yield signed whole `seconds` and a signed `nanoseconds` remainder. Mixed types, leap seconds, unknown offset `-00:00`, invalid dates and named time zones fail. No DST rules, local clock or network time are used.

## Content hashes and secure randomness

| Operation | JSON argument example | Result |
| --- | --- | --- |
| `rusthost-general.hash` | `{"algorithm":"crc32","input":{"text":"123456789"}}` | `{"hex":"cbf43926"}` |
| `rusthost-general.random-bytes` | `{"length":32}` | `base64` containing 32 bytes. Length must be 1–4,096. |
| `rusthost-general.random-integer` | `{"min":-5,"max":1}` | `value` uniformly distributed over the inclusive signed 32-bit bounds. Inverted bounds fail. |
| `rusthost-general.random-uuid` | `{}` | `uuid` containing a lowercase hyphenated UUID v4. |

For `sha256`, `blake3` or `crc32`, supply exactly one of `{"text":"abc"}` (UTF-8) and `{"base64":"YWJj"}` (raw bytes). Digests use 64 lowercase hex digits, CRC32 uses eight. These deterministic content checks do not authenticate users or store passwords. All base64 in this API uses the standard padded alphabet without line breaks.

On WASI Preview 2, `getrandom` calls `wasi:random/random`. Only a host backed by secure OS entropy is acceptable. Random operations do not accept deterministic seeds. There is no predictable fallback. Integer rejection sampling discards incomplete residue blocks and fails after 16 unsuccessful draws. The UUID builder sets version and variant bits. Reported entropy failures return `EntropyUnavailable`. A missing WASI import prevents instantiation and a host trap aborts execution. RustHost must surface those failures. Wasmtime testing alone does not establish RustHost's entropy policy.

## File operations pending host slots

These four operations have in-memory Rust implementations. The examples show intended `jobs.start` arguments using symbolic app file IDs and proposed slots. Output delivery, slot registration and cancellation require the upstream binding. Never pass paths in place of file IDs.

| Operation | JSON arguments | Granted input slots | Output |
| --- | --- | --- | --- |
| `rusthost-general.archive-inspect` | `{}` | `archive=zip_id` | `archive::inspect` returns entries with `name`, `size` in bytes and `directory`. Metadata only. |
| `rusthost-general.archive-create` | `{"names":["docs/a.txt"]}` | `input-0=text_id` | `archive::create` returns one stored ZIP for the `archive` output. |
| `rusthost-general.archive-extract` | `{"names":["docs/a.txt"]}` | `archive=zip_id` | `archive::extract` returns only the selected regular files in order, starting at `output-0`. |
| `rusthost-general.hash-file` | `{"algorithm":"sha256"}` | `source=file_id` | `digest` returns lowercase hex for up to 4 MiB, using the same algorithms as `hash`. |

```rust
let inputs = [jobs::Input { slot: "archive".into(), file: zip_id }];
let result = jobs::start("rusthost-general.archive-extract",
    r#"{"names":["docs/a.txt"]}"#, &inputs, None);
```

ZIP supports single-disk, comment-free classic archives with stored or deflated content. Limits are 64 entries, 64 KiB central directory, 2 MiB plus 64 KiB archive size, 1 MiB per file, 2 MiB total expanded and 100:1 expansion per entry. No recursive unpacking. Names use at most eight slash-separated parts, 64 bytes per part and 200 bytes overall. Use ASCII letters, digits, underscores, periods, spaces and hyphens. Empty parts, traversal, trailing periods, leading or trailing spaces, reserved device names, absolute paths, backslashes, case-insensitive collisions, links, encryption and conflicting headers fail. Extraction checks actual lengths and CRCs. Unsafe archives or incomplete selections return no files.

## Local checks on a Mac

Use the pinned Rust toolchain with `wasm32-wasip2` installed and a trusted Wasmtime CLI (tested with 48.0.12). From the repository root run

```sh
cargo build --locked --manifest-path rusthost-general/Cargo.toml --target wasm32-wasip2 --release
cargo fmt --manifest-path rusthost-general/Cargo.toml --all --check
cargo clippy --locked --manifest-path rusthost-general/Cargo.toml --target wasm32-wasip2 --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
CARGO_TARGET_WASM32_WASIP2_RUNNER=wasmtime cargo test --locked --manifest-path rusthost-general/Cargo.toml --target wasm32-wasip2 --lib --all-features
```

The build produces an rlib. The test command runs a WASI test component with no preopened folders. Neither command installs a plugin. Do not infer cross-platform loading from a successful test run.
