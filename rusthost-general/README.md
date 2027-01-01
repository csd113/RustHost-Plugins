# rusthost-general

General 0.1.0 provides 21 immediate requests and four queued file jobs for RustHost applications. The [manifest](plugin.toml) registers every operation at **0.1.0** for app callers only. All use package format 1, protocol 1 and the [`rusthost:plugin@1.0.0` component interface](https://github.com/csd113/RustHost/blob/42a095bd52fe70e50c4fbee92ea3d3578c59cbc5/wit/plugin/plugin.wit). Use the same `wasm32-wasip2` archive on compatible engines. The [engine and guest SDK revision](https://github.com/csd113/RustHost/tree/42a095bd52fe70e50c4fbee92ea3d3578c59cbc5) is pinned below. Apple Silicon is the initial validation platform. Windows and Linux execution remain unverified.

## Build and install

From the repository root with Rust 1.101.0 and the WASI Preview 2 target installed, build both tools from the SDK revision. The two `cargo install` commands place local tools under the workspace target directory.

```sh
rev=42a095bd52fe70e50c4fbee92ea3d3578c59cbc5
repo=https://github.com/csd113/RustHost
cargo install --locked --git "$repo" --rev "$rev" --root target/general-tools --features pack rusthost-package
cargo install --locked --git "$repo" --rev "$rev" --root target/general-tools rusthost
export PATH="$PWD/target/general-tools/bin:$PATH"
cargo build --locked --manifest-path rusthost-general/Cargo.toml --target wasm32-wasip2 --release
rusthost-pack plugin --manifest rusthost-general/plugin.toml \
  --binary target/wasm32-wasip2/release/rusthost_general.wasm \
  --target wasm32-wasip2 --out target/general-dist
pkg=target/general-dist/rusthost-general-0.1.0-wasm32-wasip2.rhp
rusthost-pack inspect "$pkg"
rusthost-engine package validate "$pkg"
shasum -a 256 "$pkg"
```

Compare the SHA-256 of the complete archive with a trusted copy. The tool's internal content digest covers `package.sums`. Review the unsigned origin, permissions, limits and [third-party notices](licenses/THIRD-PARTY.txt). Set `trial` to the data directory of a disposable test instance. Use the following commands only for a trusted local build. Installation enables the component by default. Add `--without secure-random` to decline entropy. In authenticated web administration, use **Plugins** to review grants, adjust budgets or disable the provider.

```sh
rusthost-engine --data-dir "$trial" plugin install "$pkg" --trust-unverified
rusthost-engine --data-dir "$trial" plugin show rusthost-general
# For an already deployed app that declared General as optional
rusthost-engine --data-dir "$trial" app approve --with plugin:rusthost-general
```

## Calling from an RHA

Use the [app bindings](https://github.com/csd113/RustHost/blob/42a095bd52fe70e50c4fbee92ea3d3578c59cbc5/docs/rha-agent-guide.md#optional-plugins-and-jobs). Declare only the operations needed in `app.toml`, review their permissions with the operator and check the visitor's rights before dispatch. For example, a text counter and ZIP download feature could request

```toml
[[plugins]]
id = "rusthost-general"
version = "^0.1"
operations = ["rusthost-general.text-count", "rusthost-general.archive-extract"]
required = false
reason = "Count words and extract selected items from a private ZIP"

[[capabilities]]
name = "files"
required = true
reason = "Read the submitted ZIP and deliver selected files to its owner"
```

```rust
let result = jobs::call("rusthost-general.text-count", r#"{"text":"Hi 🦀"}"#)?;
let counts: serde_json::Value = serde_json::from_str(&result)?;
```

Each request table row gives both arguments to `jobs::call`. The grant permits processing only the supplied data for that operation. Requests have no file access. Only the three random operations need the optional `secure-random` host service.

- Send one UTF-8 JSON object with unique field names. Arguments have a 64 KiB compact limit. Results have a 512 KiB serialized limit. Unknown fields, wrong types and malformed JSON fail.
- The engine accepts only closed schemas. For dynamic data, serialize the indicated value once into a `*_json` string, then serialize the whole object. Parse those result strings once. Escaping counts against the outer limits. The Rust library keeps its existing `schema`, `instance`, `rows` and `value` fields as actual JSON. Both representations must fit.
- The [schemas](schemas) describe the wire fields. General checks cross-field constraints and byte limits, including alternatives that the engine schema subset cannot express. Treat returned user data as untrusted when rendering or exporting it.

## Validation and tabular data

| Operation | JSON argument example | Result |
| --- | --- | --- |
| `rusthost-general.validate` | `{"schema_json":"{\"type\":\"object\",\"required\":[\"id\"],\"properties\":{\"id\":{\"type\":\"integer\"}}}","instance_json":"{\"id\":\"a\"}"}` | `valid`, `errors` and `truncated`. Each error has `path`, `schema_path` (JSON Pointers), `keyword` and masked `message`. |
| `rusthost-general.table-parse` | `{"format":"csv","text":"id,name\n01,Ada\n"}` | `{"columns":["id","name"],"rows_json":"[{\"id\":\"01\",\"name\":\"Ada\"}]"}` |
| `rusthost-general.table-write` | `{"format":"tsv","columns":["id","name"],"rows_json":"[{\"id\":\"01\",\"name\":\"Ada\"}]"}` | `{"text":"id\tname\n01\tAda\n"}` |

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
| `rusthost-general.format-parse` | `{"format":"yaml","text":"enabled: true\n"}` | `{"value_json":"{\"enabled\":true}"}` |
| `rusthost-general.format-write` | `{"format":"toml","value_json":"{\"enabled\":true}"}` | `{"text":"enabled = true\n"}` |
| `rusthost-general.date-format` | `{"value":"2024-03-01T00:15:00+01:00","offset_minutes":0}` | `{"timestamp":"2024-02-29T23:15:00Z","unix_seconds":1709248500}` |
| `rusthost-general.date-difference` | `{"start":"2024-02-28","end":"2024-03-01"}` | `{"days":2}` |

Both format operations accept `yaml` or `toml`. Pass the returned `value_json` string unchanged to the writer. Limit trees to 8,192 nodes and depth 16, and emitted documents to 64 KiB. Use string keys, JSON-compatible integers and finite binary64 fractions. Numeric parsing can round. Quote exact decimal values and large identifiers. Key order, comments, textual number spelling and layout are discarded. The writer reads its own result back and rejects changes to the JSON value.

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

On WASI Preview 2, `getrandom` calls `wasi:random/random`. RustHost supplies OS-backed entropy. There is no caller-provided seed or predictable fallback. Integer rejection sampling discards incomplete residue blocks and fails after 16 unsuccessful draws. The UUID builder sets the version and variant bits.

## File jobs

Call `jobs::start(operation, args_json, &inputs, None)` with the first three columns below. Each job needs the exact operation grant and private app files. An input is a `jobs::Input` with a slot and an authorized file ID. Repeat a slot for multiple distinct files in order. Never pass a path. Files below are additional to the JSON result.

| Operation | JSON arguments | Input slots | JSON result and output slots |
| --- | --- | --- | --- |
| `rusthost-general.hash-file` | `{"algorithm":"sha256"}` | One `source` up to 4 MiB | `{"hex":"…"}` using the same algorithms as `hash`. No output file. |
| `rusthost-general.archive-inspect` | `{}` | One `archive` | `{"entries":[{"name":"a.txt","size":3,"directory":false}]}` with sizes in bytes. Metadata only. |
| `rusthost-general.archive-create` | `{"names":["a.txt","b.txt"]}` | 1–64 `source` files, one per name | Echoes `names` in order. One `archive` output of type `application/zip`. |
| `rusthost-general.archive-extract` | `{"names":["b.txt","a.txt"]}` | One `archive` | Echoes 1–64 distinct names. One `file` output per selection in that order, each `application/octet-stream`. |

`archive` accepts `application/zip` and `application/octet-stream`. The `source` slot accepts both plus `text/plain`, `text/csv`, `text/tab-separated-values`, `application/json`, `application/pdf`, `image/png`, `image/jpeg` and `image/webp`. File labels do not prove content. The broker verifies grants, media and counts. Each file handle is consumed once.

```rust
let inputs = [jobs::Input { slot: "archive".into(), file: zip_id }];
let job = jobs::start("rusthost-general.archive-extract",
    r#"{"names":["b.txt","a.txt"]}"#, &inputs, None)?;
// Store job against the owner. In a later authorized request
let status = jobs::status(&job)?;
if matches!(status.state, jobs::State::Succeeded) {
    // Check result_json and match each output by order, slot, media_type and size.
    // Store output.file against that owner before allowing downloads.
}
```

Handle admission errors immediately. Poll queued or running work at modest intervals and display `status.progress` when present. Call `jobs::cancel(&job)?` to request cancellation and check the terminal state. General polls at stage boundaries and between transfers. RustHost also interrupts execution and publishes files only after successful validation. Failed or cancelled jobs have no usable outputs.

ZIP supports single-disk, comment-free classic archives with stored or deflated content. Limits are 64 entries, 64 KiB central directory, 2 MiB plus 64 KiB archive size, 1 MiB per file, 2 MiB total expanded and 100:1 expansion per entry. No recursive unpacking. Names use at most eight slash-separated parts, 64 bytes per part and 200 bytes overall. Use ASCII letters, digits, underscores, periods, spaces and hyphens. Empty parts, traversal, trailing periods, leading or trailing spaces, reserved device names, absolute paths, backslashes, case-insensitive collisions, links, encryption and conflicting headers fail. Extraction checks actual lengths and CRCs. Unsafe archives or incomplete selections return no files.

## Limits and troubleshooting

Each invocation gets a fresh instance with at most 64 MiB of guest memory, 4,096 host calls and 64 KiB of entropy. Inputs and outputs each have an aggregate 4 MiB file budget. The ZIP limits above are tighter. Entire files must fit in memory. Lower operator budgets and RHA deadlines take precedence. There are no plugin settings, persistent state, network connections, ambient filesystem access, shell, scripts, native fallback or telemetry.

Check the immediate error code and, for a started job, its terminal state and `status.error`. Keep arguments, output, filenames and entropy out of logs.

| Code | Handling |
| --- | --- |
| `invalid-arguments` | Check schemas, embedded JSON, choices, file grants and semantic constraints. A valid schema with a nonmatching instance instead returns `valid: false`. |
| `limit-exceeded` | Reduce data size, output expansion or work. Check operator limits. |
| `not-approved` | Review the app grant and, for random calls, the entropy grant. An optional provider absent at approval also gives this code. |
| `not-installed`, `disabled` | With an existing grant, check installation and enablement. Keep unrelated optional features available. |
| `unavailable` | The service or OS entropy failed. Do not substitute a weaker generator. |
| `queue-full`, `timed-out`, `cancelled` | Check job state and discard incomplete results. Retry only if appropriate. |
| `internal`, `plugin-crashed` | Treat malformed results and guest traps as failures. Check the build, host compatibility and resource budgets. |

## Local checks

Run in `rusthost-general/` in addition to the locked component build and package checks above.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --target wasm32-wasip2 --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked --workspace --all-features
```
