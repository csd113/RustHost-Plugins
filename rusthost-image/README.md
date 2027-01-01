# RustHost Image

Image inspects, transforms and converts one host-supplied file per job. A default conversion creates a **lossless WebP** and removes identifying metadata. JPEG and PNG are also available for stills. Animated GIF and WebP sources convert to animated WebP.

Animated WebP **input** and its first-frame preview are available in this development source. The published 0.1.0 packages predate that support.

This is the `rusthost-image` 0.1.0 plugin for [issue 6](https://github.com/csd113/RustHost-Plugins/issues/6). The SDK, package reader and packer use [RustHost 58875c4f](https://github.com/csd113/RustHost/tree/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c), plugin protocol 1. Native CI is configured for macOS and Linux on ARM64 and x86-64, and Windows on x86-64 MSVC. Packaging uses the same five targets. Check the [official catalogue](../README.md#installing-and-updating-one-plugin) for availability.

## Install and run

Use a package for the engine's exact target. Inspect the identity, version, publisher, digest, compatibility and operations before accepting any native executable. A plugin has the privileges of the account running RustHost. Compare a downloaded archive's SHA-256 with a trusted receipt.

Once the first stable release is available, run `rusthost-engine plugin check-updates --source official`, review `rusthost-engine plugin available` and install with `rusthost-engine plugin install rusthost-image --source official`. Repeat the manual check before `rusthost-engine plugin update rusthost-image`. RustHost checks the immutable GitHub release and archive SHA-256.

Offline files have no managed GitHub provenance. Verify the origin and archive SHA-256 independently and inspect the package with `rusthost-engine package inspect FILE.rhp` before granting trust. Use `plugin disable rusthost-image` to stop new jobs, `plugin enable rusthost-image` to resume and `plugin remove rusthost-image` to uninstall while retaining settings and state.

For an offline **development** test with an unsigned package you built and trust, run the following against a disposable engine instance. Replace `data` with the path to that instance's private data directory.

```sh
package=./dist/rusthost-image-0.1.0-aarch64-apple-darwin.rhp
rusthost-engine package inspect "$package" --data-dir data
rusthost-engine plugin install "$package" --yes --trust-unverified --data-dir data
rusthost-engine plugin show rusthost-image --data-dir data
rusthost-engine plugin settings rusthost-image --data-dir data
```

A local file stays offline. `--yes` alone cannot authorize an unsigned file. Use the official source for managed installations. Operators explicitly request catalogue checks, downloads, installation and updates. Image makes no network connections, runs no external commands and sends no telemetry.

These examples assume the input files are in the current folder. Use `--json` for machine-readable CLI replies.

```sh
rusthost-engine plugin call rusthost-image.inspect --args '{}' \
  --input source=marker.png --data-dir data
rusthost-engine plugin call rusthost-image.convert --args '{}' \
  --input source=marker.png --out results --data-dir data
rusthost-engine plugin call rusthost-image.convert \
  --args '{"format":"webp","lossless":false,"quality":85}' \
  --input source=marker.jpg --out results --data-dir data
rusthost-engine plugin call rusthost-image.thumbnail \
  --args '{"width":256,"height":256}' \
  --input source=scene.png --out results --data-dir data
rusthost-engine plugin call rusthost-image.convert --args '{}' \
  --input source=twice.gif --out results --data-dir data
rusthost-engine job list --data-dir data
```

To stop an operator job, use `rusthost-engine job cancel NUMBER --data-dir data` with the number from that instance. Submit independent jobs for a batch. RustHost schedules and supervises them, and chooses the final filenames under `--out`. The original is always read-only to Image.

Use `plugin disable rusthost-image` and `plugin enable rusthost-image` on the same instance. `plugin remove rusthost-image` keeps settings and state. A duplicate install at 0.1.0 returns `conflict`. Removing and installing the identical file again preserved both settings and a private state marker in the local test. A different unsigned package needs separate approval to reuse data. A real version increase remains to be tested with a future approved build. See the [engine's update and rollback rules](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/docs/operations.md#plugins).

## File and operation contract

Every operation is a job on an on-demand process. Each takes exactly one `source`. The host authorizes each operation ID and provides a private read-only input. No path, URL, destination or executable is an argument.

| Operation | Grant and callers | Arguments | Files returned |
| --- | --- | --- | --- |
| `rusthost-image.inspect` | Read and validate the source. App, operator or plugin | `{}` | None |
| `rusthost-image.convert` | Read and convert. App, operator or plugin | [Conversion options](schemas/convert-params.json) | One `image` |
| `rusthost-image.thumbnail` | Read and create a preview. App, operator or plugin | [Required width and height](schemas/thumbnail-params.json) | One WebP `image` |
| `rusthost-image.convert-with-exif` | Explicit permission to copy sensitive EXIF. App or operator, with `allow_exif` enabled | Same conversion options, source must have supported EXIF | One `image` |

[Inspection](schemas/inspect-result.json) returns `format`, `bytes`, upright `width` and `height`, `alpha` (any non-opaque pixel), `frames`, `duration_ms` (one cycle) and `play_count` (complete cycles, zero for infinite playback). A still reports `1, 0, 1` for those last three fields. Inspection decodes every displayed canvas, including all GIF and WebP frames. It reports no names, paths or raw metadata.

[Conversion results](schemas/convert-result.json) describe the **output** and add `lossless` and `exif_retained`. The image travels as a separate host file reference. Its private output name is `image.webp`, `image.jpg` or `image.png` with `image/webp`, `image/jpeg` or `image/png` respectively. The result reports actual bytes even when compression grows a file. A conversion always encodes a new image.

### Transform order and options

1. Validate the file and decode it. Apply HEIF presentation transforms where applicable, normalize supported colour to sRGB, compose GIF or WebP rectangles into visible frames and apply any remaining EXIF orientation.
2. Optionally `crop` in the upright image. Supply integer `x` and `y` from the top left and positive `width` and `height`. The rectangle must fit entirely.
3. `rotate` clockwise by 0, 90, 180 or 270 degrees. Then apply `flip_horizontal` and `flip_vertical` in those axes. Both default to false.
4. Set either `width` or `height` for proportional sizing, rounded to the nearest pixel with a minimum of one. Setting both requests an exact size, which can distort or enlarge. With neither, keep the current size. Thumbnail takes only the two box dimensions, preserves proportions and never enlarges. Filtering uses area reduction, bilinear enlargement and alpha-weighted colours.
5. Choose `format` from `webp` (default), `jpeg` or `png`. Only WebP accepts `lossless`, which defaults to true. Lossless uses VP8L. `"lossless":false` uses VP8 with a separate alpha plane when needed. JPEG and lossy WebP accept integer `quality` 1–100, default 85. Quality 100 remains lossy. Encoding effort is fixed by the codecs. PNG and lossless WebP reject a quality option.
6. For JPEG with transparent pixels, explicitly choose `"background":[255,255,255]` for white or another RGB triplet of bytes. Only JPEG accepts a background. Image blends straight alpha in the normalized 8-bit colour space. Lossless means exact encoding of the transformed raster, after any colour conversion, precision reduction and resizing.

Unknown fields, invalid types and incompatible option combinations fail. The [manifest](plugin.toml) binds each schema, caller, file slot and permission.

## Format, colour and privacy boundaries

Image checks signatures, container structure, declared sizes and actual decode results. A specific MIME type must match. `application/octet-stream` is also accepted because this host can supply it for TIFF and HEIF. A browser's declaration cannot select a decoder.

| Source | Supported input | Output |
| --- | --- | --- |
| `image/jpeg` | One 8-bit grayscale or three-component JPEG, up to 64 scans | WebP, JPEG, PNG |
| `image/png` | Static PNG, including indexed, interlaced, 16-bit and transparent samples | WebP, JPEG, PNG |
| `image/webp` | Static VP8, VP8 with ALPH, or VP8L within the entropy table budget | WebP, JPEG, PNG |
| `image/webp` | Animated VP8X with ANIM and one or more ANMF rectangles using those same codecs | WebP only |
| `image/bmp` | Bottom-up 24/32-bit RGB or standard 32-bit BGRA masks | WebP, JPEG, PNG |
| `image/tiff` | Classic, single-page, chunky 8-bit gray/RGB strips with optional straight alpha. Plain, LZW, Deflate or PackBits | WebP, JPEG, PNG |
| `image/heic`, `image/heif` | HEVC still subset below. Inspection reports `heic` | WebP, JPEG, PNG |
| `image/gif` | Single picture or composited animation | WebP only |

APNG, multi-picture JPEG, additional TIFF pages, CMYK JPEG, unsupported HEIF presentations and unrecognized critical data fail explicitly. No original-file fallback. The output side limit is 16,384 pixels for VP8L, 16,383 for VP8 and 65,535 for JPEG, still subject to operator limits.

**WebP playback.** Image starts with transparent black and treats the ANIM background colour as a hint. Each rectangle replaces its region or blends over it using straight alpha in 8-bit sRGB. Disposal clears only that rectangle to transparent after display. Conversion applies orientation and requested transforms to each visible canvas and writes full-canvas replacement frames. It preserves millisecond delays and the ANIM play count directly, including infinite playback and single-frame animation containers. Both lossless and quality-controlled lossy WebP are available. JPEG, PNG, EXIF retention, unknown chunks, duplicate metadata and mismatched frame dimensions are refused for animated WebP.

For animated WebP, `rusthost-image.thumbnail` returns a still lossless WebP of the first composited, oriented canvas. It validates the entire source before publication. Frame, duration and cumulative source limits include later frames, while only one destination canvas counts toward total work. Animated GIF thumbnails retain their existing animation.

**GIF playback.** The compositor draws each offset rectangle over a transparent canvas, skips transparent indices, snapshots the result, then retains it, clears the rectangle to transparent or restores the previous canvas as directed. Each full-canvas ANMF replaces the previous frame without blending. Every transform applies to every displayed frame. Durations are centiseconds multiplied by 10. A missing loop extension means one playback. Netscape zero means infinite. A positive repeat count of 1 or 2 means 2 or 3 complete plays. 65,535 repeats cannot fit and are refused. Single-frame GIFs produce still WebP. Both VP8L and VP8 with lossless alpha support animation. Browsers may normalize very short delays. See the [WebP container](https://developers.google.com/speed/webp/docs/riff_container) and [Chromium repetition semantics](https://chromium.googlesource.com/chromium/src/+/HEAD/cc/paint/image_animation_count.h).

**HEIC.** Image handles a primary HEVC still or a uniform rectangular grid, including a matching auxiliary alpha picture or grid. It checks coded and visible sizes, references, unique property associations, tile counts and padded work. Channel counts, chroma sampling and both sample depths must agree with the coded picture. It accepts 8- or 10-bit samples under the supported SDR policy and converts to RGBA8. Local synthetic checks used lossless 8-bit pictures. Clean aperture, rotation and mirroring are applied in container order. A declared container rotation or mirror takes precedence over EXIF orientation. An auxiliary plane must match the primary geometry. Supported files use one local extent per item, a single independent intra picture per coded item and parameter sets in the HEVC configuration. External references, protected items, nested or transformed tiles, unsupported layers, in-band parameter changes, additional visible pictures, sequences, gain maps and HDR presentations are outside the subset. No HEIC encoder or video pipeline is exposed.

**Colour.** An untagged ordinary raster is assumed sRGB. PNG 16-bit samples reduce to 8 bits. Supported RGB matrix/TRC ICC profiles are converted to sRGB before stripping. Image rejects duplicate ICC tag signatures, directories over 4,096 tags, LUT profiles, unsupported transfer functions and unsupported PNG gamma or primaries. For HEIC the container colour declaration takes priority over the coded signal. Supported matrices include identity, BT.709 and BT.601, with unspecified matrix interpreted as BT.601. Supported colour interpretations include sRGB, BT.709 and Display P3 with sRGB transfer. No tone mapping. Outputs use the resulting 8-bit sRGB samples without copying private profiles.

**Privacy.** Normal conversion and thumbnails rebuild the output from pixels. They omit EXIF/GPS, XMP, comments and embedded thumbnails. Retaining EXIF requires both `allow_exif = true` and a separate grant and call to `rusthost-image.convert-with-exif`. That job accepts an existing EXIF record from JPEG, PNG, static WebP or HEIC. It normalizes the main orientation tag to 1. Remaining EXIF can identify the source and include a thumbnail of the uncropped original. Other tags can describe the old dimensions. Keep this operation disabled for untrusted uploads. Missing EXIF, oversized JPEG metadata and unsupported retention requests fail. There is no general metadata pass-through.

## Limits, progress and recovery

RustHost persists generic `[limits]` and Image `[settings]` together in `rusthost-data/plugins/rusthost-image/settings.toml`. Use the administration panel or `plugin settings`. The [settings schema](schemas/settings.json) describes units and next-job application. Each process handles one active call. The defaults allow two jobs and one processing worker per process. Raising `worker_threads` does not create a pool. The SDK also has control threads. The host defaults here are `job_timeout = "2 min"` and `max_job_output = "128 MiB"`.

```sh
rusthost-engine plugin settings rusthost-image --set max_width=8192 --data-dir data
rusthost-engine plugin settings rusthost-image --set limits.max_concurrent_jobs=1 --data-dir data
```

| Setting | Default | Scope |
| --- | ---: | --- |
| `max_input_bytes` | 67,108,864 | File size before bounded reads |
| `max_output_bytes` | 134,217,728 | Minimum of this and the host's byte allowance |
| `max_width`, `max_height` | 16,384 each | Source, upright image, HEIC picture and destination |
| `max_source_pixels`, `max_destination_pixels` | 24,000,000 each | Per canvas |
| `max_frames` | 240 | Source frame count |
| `max_total_pixels` | 128,000,000 | Source and destination canvases over all frames plus padded HEIC pictures |
| `max_duration_ms` | 120,000 | Delays in one animation cycle |
| `max_metadata_bytes` | 4,194,304 | Metadata and ancillary expansion, including compressed PNG text and profiles |
| `max_heic_tiles` | 256 | All coded pictures including alpha. HEIF tables also have a 4,096-entry safety bound |
| `max_working_bytes` | 1,073,741,824 | Estimated simultaneous storage per job |
| `allow_exif` | false | Enable the separate EXIF operation |

The memory check includes two input lengths, four metadata lengths and an 8 MiB allowance, then estimates the live allocations of each phase. It budgets full rasters, GIF canvases and disposal storage, orientation and resize intermediates, compressed frame buffers and codec scratch. HEIC accounts for padded tiles and active planes. VP8 input reserves an extra 16 MiB for a declared partition and two payload lengths for compressed copies. WebP entropy tables can consume memory independently of dimensions. The estimate for complex lossless streams and compressed alpha can exceed the budget even for a small canvas. Raising a pixel limit alone need not admit an image. A 12 MP PNG fits the defaults with headroom in both WebP modes. The pixel cap alone does not guarantee a 24 MP encode will fit.

This is conservative admission control. Codecs allocate some buffers internally, and the engine supplies no portable hard RAM or CPU ceiling. Plan for up to two per-job budgets at the defaults, plus the host and process overhead. Reduce concurrency on smaller machines. Each process retains one composited frame and, when required, its previous canvas. It writes a private exclusive work file, checks encoded dimensions, mode, pixels or decodability, flushes and closes, then moves it atomically without replacement to the declared output. RustHost counts work and output together and owns final delivery and cleanup after process termination.

Stage names include `inspecting`, `decoding`, `orienting`, `resizing`, `encoding`, `checking pixels` and `validating`. Only completed frames or tiles supply fractions, relative to that stage. Show an indeterminate state otherwise. Cancellation and deadlines are checked between blocks, scanlines, frames, tiles and substantial stages. Some calls, especially a single VP8 encode, cannot be interrupted internally. RustHost can terminate an unresponsive process.

| Failure | What to check |
| --- | --- |
| `invalid-arguments` | Slot, JSON schema, crop, quality mode or JPEG background |
| `unsupported-input` | Actual bytes, MIME mismatch, truncation, unsupported colour, multiple pictures or unsupported playback |
| `limit-exceeded` | Source, cumulative work, memory estimate and both output allowances |
| `not-approved` | Exact operation grant and operator EXIF policy |
| `cancelled`, `timed-out` | Discard this attempt. Try a smaller job or review the timeout |
| `internal` | Private job directory, disk space, conflicting filename or failed output verification |
| `not-installed`, `disabled`, `unavailable` | Check `plugin list` and `plugin show rusthost-image` on the owning host |

## Application handoff for RustHost #62 B

Request exactly the operations your application needs. For multipart uploads and a conversion with a thumbnail, include these entries in `app.toml`. Approval stays with RustHost.

```toml
[[capabilities]]
name = "files"
required = true
reason = "Receive an uploaded image and serve its converted copies"

[[plugins]]
id = "rusthost-image"
version = "^0.1"
operations = ["rusthost-image.convert", "rusthost-image.thumbnail"]
required = true
reason = "Make a WebP download and a smaller preview of the chosen image"
```

The following Rust guest helpers use [`rusthost:app@1.0.0`](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/wit/app.wit) and the `bindings` module convention in the [published test guest](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/tests/fixtures/test_app/src/lib.rs). They type-check with `wit-bindgen` 0.64.1 on `wasm32-wasip2`. The application must check the logged-in visitor's ownership **before** providing any job or file ID to these helpers.

```rust
use bindings::rusthost::app::{
    http::{Content, Request},
    jobs,
    types::Error,
};

pub fn start_conversion(request: &Request) -> Result<Option<String>, Error> {
    let form = request.body.form()?;
    let [upload] = form.files.as_slice() else { return Ok(None) };
    let inputs = [jobs::Input {
        slot: "source".into(),
        file: upload.file.clone(),
    }];
    let args_json = r#"{"format":"webp","lossless":false,"quality":85}"#;
    jobs::start("rusthost-image.convert", args_json, &inputs, None).map(Some)
}

pub fn poll(job_id: &str) -> Result<(jobs::JobStatus, Option<Content>), Error> {
    let status = jobs::status(job_id)?;
    let content = if matches!(status.state, jobs::State::Succeeded) {
        status.outputs.iter()
            .find(|out| out.slot == "image" && out.media_type == "image/webp")
            .map(|out| Content::File(out.file.clone()))
    } else {
        None
    };
    Ok((status, content))
}

pub fn cancel_conversion(job_id: &str) -> Result<(), Error> {
    jobs::cancel(job_id)
}
```

Read the body once. Handle a missing or multiple upload as an invalid request. `jobs::start` registers the input with the job. Record the returned opaque job ID against its owner. A thumbnail job uses the same `source` slot and `{"width":256,"height":256}`. Show `status.state` and, when available, `status.progress.stage` and its optional `fraction`. Parse `status.result_json` on success and handle `status.error` on failure. Return the authorized `Content::File` in the guest HTTP response only after success. Treat a missing declared output as a failure. Keep file access scoped to the same owner throughout preview, download and cancellation.

The [separate webpage checkpoint](https://github.com/csd113/RustHost/issues/62) still needs a real unpackaged app, a “Drag image here” drop area, picker fallback, live status, preview and download. To exercise it, create a 63×39 RGB grid with red, green and blue values `19x`, `13y` and `x + 3y` modulo 256, and save as PNG and JPEG. A default PNG conversion should preserve every sample. Compare JPEG conversion with the decoded raster. Preview a 1920×1080 source at 256×144. Add EXIF orientation 6 and a synthetic GPS marker to the grid. Expect a clean 39×63 output. Try a truncated file, a width limit of 50 and cancellation during a larger job. Confirm no partial download, no deletion of prior results, and uninterrupted ordinary hosting.

## Build and verification

Use Rust 1.101.0 and the plugin lockfile. From the repository root, with `rusthost-pack` built from the same immutable revision as the SDK, the native Apple Silicon example is

```sh
cargo fmt --manifest-path rusthost-image/Cargo.toml --check
cargo check --locked --manifest-path rusthost-image/Cargo.toml --all-targets
cargo clippy --locked --manifest-path rusthost-image/Cargo.toml --all-targets --all-features -- \
  -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked --manifest-path rusthost-image/Cargo.toml --all-features
cargo build --release --locked --manifest-path rusthost-image/Cargo.toml
rusthost-pack plugin --manifest rusthost-image/plugin.toml \
  --binary target/release/rusthost-image --target aarch64-apple-darwin --out ./dist
```

Build for the native target you actually use. The packer adds the target and any platform suffix. The source manifest stays target-neutral. Only the binary, packaged manifest, referenced schemas, README, license, notices and package checksums belong in this unsigned archive. Use the repository release checks for packaging and privacy. Keep debug and path mapping files private.

The executable tests use SDK messages and a private file tree. They exercise the seven input paths, catch a short JPEG scanline read, check split PNG and GIF streams and excess TIFF strip expansion, verify exact composited GIF pixels and loop counts, enforce HEIC item and alpha budgets, detect lost WebP alpha, check orientation and both EXIF grants, and ensure failures clean up without overwriting existing files. For the four-frame GIF, use transparent index 0 and red, green and blue indices 1–3. On a 4×1 canvas, draw `101` at x=0 (keep), `22` at x=1 (restore previous), `33` at x=2 (clear background) and `01` at x=0 (keep). Expect `1010`, `1220`, `1033` and `1100` with 180, 260, 330 and 410 ms durations.

Separate development checks decoded still and animated results with `wml2` and `webp-rust`, outside the plugin dependency graph. A larger 32×24 transparent fixture with those delays was played alongside both WebP versions in headless Chrome 159. The absent, finite 1 and finite 2 repeat cases stopped at the last frame after 1, 2 and 3 plays respectively. Explicit zero continued. Independent decoding confirmed every lossless canvas and alpha sample. Converting a 63×39 Display P3 grid to sRGB agreed with the [CSS Color 4 matrices](https://www.w3.org/TR/css-color-4/#color-conversion-code) to within one 8-bit level per channel. Lossy colours can differ, especially at sharp boundaries.

### Measurements behind the defaults

The following development measurements used a 12-core Apple M2 Pro with 16 GiB on macOS 27.3, release build, one worker, six fresh process runs per case. Times are median SDK call to reply, including output verification, with the observed range in parentheses. RSS is the highest per-process maximum reported by `/usr/bin/time -l`. All images were synthetic. Results depend on content and machine.

| Workload → WebP | Input bytes | Output bytes | Median ms (range) | Peak MiB |
| --- | ---: | ---: | ---: | ---: |
| 128×96 transparent PNG, lossless | 1,347 | 450 | 5.6 (5–9) | 3.5 |
| 1024×768 sharp graphic, lossless | 23,248 | 2,420 | 13 (12–14) | 9.7 |
| 1920×1080 noisy landscape PNG, lossless | 5,918,854 | 2,364,660 | 113 (101–134) | 41.1 |
| Same, quality 85 | 5,918,854 | 377,490 | 258 (171–642) | 36.4 |
| 4000×3000 PNG, lossless | 34,221,654 | 13,682,446 | 657 (565–1,621) | 223.1 |
| Same, quality 85 | 34,221,654 | 2,123,290 | 1,210 (954–1,929) | 177.7 |
| 608×544 tiled HEIC, lossless | 774,790 | 377,356 | 63 (58–70) | 16.3 |
| 384×288 GIF, 48 frames, lossless | 28,077 | 13,364 | 39 (37–53) | 5.9 |
| Same, quality 85 | 28,077 | 78,280 | 148 (141–162) | 8.3 |

At 1080p, VP8 quality 25, 75, 95 and 100 yielded 24.01, 28.94, 36.79 and 42.56 dB RGB PSNR. The lossless run matched the intended raster byte for byte. Two simultaneous 12 MP quality-85 jobs reached roughly 355 MiB combined sampled RSS and 11.8–24.0 MP/s together across three runs. Per-process sampling showed three threads, with one active processing thread. In cancellation trials under varying load, a GIF frame boundary took up to 8 ms to reach. An in-progress 12 MP lossy encode took up to 682 ms to return after cancellation. These are observations without a latency guarantee.

### Dependencies and distribution

All image decoding, encoding and processing runs in Rust. The native executable uses platform filesystem APIs, including `renamest` for exclusive rename. No system codec, media executable, helper process or online service is required.

| Locked crate | Use and feature choices |
| --- | --- |
| `image-webp` 0.2.5 | VP8L, quality-controlled VP8, ALPH and independent frame payloads for the plugin's RIFF animation writer |
| `gif` 0.14.2 | Indexed frames, `std` and `raii_no_panic` only. Image interprets extensions and disposal |
| `heic-rs` 0.2.0 | HEVC stills and HEIF primitives, `std` only, no Rayon |
| `zune-jpeg` 0.5.19, `zune-png` 0.5.4, `zune-bmp` 0.5.3 | `std` only. PNG also uses `crc32fast` and `miniz_oxide` to check complete streams and ancillary expansion |
| `zune-tiff` 0.5.0 | Single-threaded strip decoding without default features. Image verifies disjoint strips and exact expansion, using `weezl` 0.1.12 for LZW and `miniz_oxide` 0.9.1 for Deflate |
| `jpeg-encoder` 0.7.1 | JPEG encoding |
| `moxcms` 0.9.3 | Matrix colour transforms without default features |

The pilot tested `wml2` 0.1.1 with its `webp-rust` 0.5.0 backend. It conflated missing and infinite GIF loops, forwarded finite repeat counts without the initial play and rejected animated lossy alpha. The selected codecs let Image control those semantics and avoid shipping a second WebP implementation. Recheck dependencies, features, security advisories, uninterruptible stages, allocation estimates and output fidelity when updating.

Image uses the [MIT license](LICENSE). [Third-party notices](licenses/THIRD-PARTY.txt) include the exact registry checksums or Git revisions and license texts. This software is based in part on the work of the Independent JPEG Group. The `heic-rs` notice grants no HEVC patent rights. Review distribution requirements for intended jurisdictions before release.
