# RustHost Transcode

Transcode inspects local media, extracts video frames, converts video and standalone audio, and measures audio waveforms. It runs on demand as a separate native process. The executable contains the selected OxideAV software codecs and a WaveGraph ALAC decoder. It needs no external converter, FFmpeg installation, network access, hardware encoder or Image plugin.

**Version 0.1.0** uses plugin format and protocol 1. The SDK, package reader and packer share [RustHost revision 58875c4f](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/docs/architecture/application-and-plugin-platform.md). Installation and media playback were exercised on Apple Silicon macOS. CI targets macOS and Linux on Arm64 and x86-64, plus Windows x64. Packaging uses the same five targets. Check the [official catalogue](../README.md#installing-and-updating-one-plugin) for availability.

## Managed installation and updates

Once the first stable release is available, run `rusthost-engine plugin check-updates --source official`. Review `rusthost-engine plugin available` and use `rusthost-engine plugin install rusthost-transcode --source official` to install the compatible native package. Repeat the check before requesting `rusthost-engine plugin update rusthost-transcode`. Checks and updates are manual. RustHost checks the immutable GitHub release and archive SHA-256.

## Install and verify offline

Offline files have no managed GitHub provenance. Verify the origin and archive SHA-256 independently and inspect the package with `rusthost-engine package inspect FILE.rhp` before granting trust.

### Unsigned development builds

Build from the repository root with the pinned Rust 1.101.0 toolchain. Use the matching `rusthost-pack` from the engine's `rusthost-package` crate with feature `pack`. Set `DIST` to a fresh private destination. The example uses the native macOS or Linux binary. On Windows supply the `.exe` file.

```sh
cargo build --locked --release --manifest-path rusthost-transcode/Cargo.toml
target=$(rustc -vV | sed -n 's/^host: //p')
rusthost-pack plugin --manifest rusthost-transcode/plugin.toml \
  --binary "${CARGO_TARGET_DIR:-target}/release/rusthost-transcode" \
  --target "$target" --out "$DIST"
package="$DIST/rusthost-transcode-0.1.0-$target.rhp"
shasum -a 256 "$package"
rusthost-pack inspect "$package"
rusthost-engine package inspect "$package"
```

Compare the whole archive's SHA-256 with the trusted build record. Check its target, package digest, permissions and identity. A valid checksum alone cannot authenticate a publisher. Native plugins run with the host account's access. Use the following explicit trust flag **only** for an unsigned build whose source and provenance you have verified. Run the engine commands against the intended private instance.

```sh
rusthost-engine plugin install "$package" --no-enable --trust-unverified
rusthost-engine plugin enable rusthost-transcode
rusthost-engine plugin settings rusthost-transcode
rusthost-engine plugin call rusthost-transcode.probe --input source=clip.mp4
rusthost-engine plugin call rusthost-transcode.video --args '{"max_width":640}' \
  --input source=clip.mp4 --out "$OUTPUT_DIR"
```

Use an empty private `OUTPUT_DIR`. Use `plugin disable rusthost-transcode` to stop new work, `plugin enable rusthost-transcode` to resume or `plugin remove rusthost-transcode` to uninstall. RustHost owns installation and settings. Review any request to reuse saved data when reinstalling. Installing different bytes of the same version is a reinstall. RustHost refuses identical bytes. Managed installation needs a trusted catalogue and operator approval.

## Jobs for applications

Use the [app WIT](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/wit/app.wit) and request only the operations the app needs. For example, a video upload and preview app can request an optional converter in `app.toml`.

```toml
[[capabilities]]
name = "files"
required = true
reason = "Accept video uploads and serve completed conversions"

[[plugins]]
id = "rusthost-transcode"
version = "^0.1"
operations = ["rusthost-transcode.video"]
required = false
reason = "Convert uploaded videos to WebM"
```

Approve the app's grants after enabling the plugin. Reapprove if the optional operation was unavailable at first approval. Each job accepts exactly one approved file ID in `source`. RustHost checks the concrete media type against [plugin.toml](plugin.toml) before dispatch. Transcode inspects the bytes even for `application/octet-stream` and ignores filename extensions.

```rust
// In a Rust handler using the generated rusthost:app jobs bindings
let input = jobs::Input { slot: "source".to_owned(), file: upload.file.clone() };
let id = jobs::start("rusthost-transcode.video", r#"{"max_width":640}"#, &[input], None)?;
// Associate the job with its owner before exposing a status URL.
let status = jobs::status(&id)?;
```

Check ownership on every poll, cancellation and file response. Use `jobs::cancel(&id)` when requested. Display the current stage and its optional fraction. Fractions measure processed frames or packets within a pass. Inspection, finalization and file checks can be indeterminate. Only `succeeded` makes the result usable. Read `result_json` for metadata and use the returned `media` file ID with `content.file` for authorized preview, range requests and download. Never pass paths, media bytes, URLs or command options in JSON.

| Operation | Example argument object | Result |
| --- | --- | --- |
| `rusthost-transcode.probe` | `{}` | Container, bytes, available timing and track metadata |
| `rusthost-transcode.video` | `{"profile":"mp4-h264","quality":70,"max_height":720}` | One video file and its checked metadata |
| `rusthost-transcode.frame` | `{"time_us":350000}` | One BMP in `media` with the decoded picture timestamp and dimensions |
| `rusthost-transcode.audio` | `{"format":"mp3","bitrate_kbps":160}` | One recording and its checked metadata |
| `rusthost-transcode.waveform` | `{"track":1,"bins":512}` | Peak and RMS arrays with timing, no file |

Probe walks the container, headers and packets without decoding every picture. A later decode can still reject damaged data. [Media results](schemas/media.json) identify each present track by zero-based `track` and `codec`. Video includes coded and display dimensions, clockwise `rotation` in degrees, frame count and optional nominal `frame_rate`. Audio includes `sample_rate` in Hz and `channels`. Optional `duration_us` is presentation time in microseconds. Missing values indicate unavailable information. Variable frame timestamps take precedence over a nominal rate.

## Video thumbnails with Image

Grant the app `rusthost-transcode.frame` and [`rusthost-image.thumbnail`](../rusthost-image/README.md) separately. Submit the original video in `source`. After success pass the returned `media` file ID to Image in its `source` slot with, for example, `{"width":250,"height":250}`. Serve the WebP from Image's `image` slot after checking ownership. Transcode never calls Image or chooses an application fallback.

[Frame selection](schemas/frame.json) uses the picture on screen at `time_us`, measured from video start. Omit the time for 10% of the video duration capped at one second. The target must precede the video end, even when the soundtrack runs longer. Transcode inspects the full container, then decodes from the first keyframe until it reaches or passes the target or drains the decoder. Later requests can cost as much as decoding the entire movie. [The result](schemas/frame-result.json) reports the selected decoded `pts_us`, which can precede the request, plus `width`, `height` and `bytes`.

The intermediate file is a metadata-free 24-bit BMP (`image/bmp`). Rotation, pixel aspect and even rounding follow video conversion. The file costs 54 bytes plus three bytes per pixel with each row padded to four bytes. The writer checks the output grant before picture decoding. It accepts BT.601 or BT.709 matrices and full or limited range, defaulting to limited BT.601 when unspecified. PQ, HLG and other matrices are unsupported. Image handles final resizing and compression.

## Tested media

| Source container | Video | Audio |
| --- | --- | --- |
| Non-fragmented MP4 | H.264 or H.265 | AAC-LC or none |
| WebM | VP8, VP9 or AV1 | Opus, Vorbis or none |
| Standalone MP4/M4A or ADTS | — | AAC-LC, plus MP4 waveform inputs below |
| Single-stream Ogg | — | Opus or Vorbis |
| MPEG audio, native FLAC, RIFF/WAV | — | MP3, FLAC or PCM16, plus waveform inputs below |

VP8 requires visible frames, an initial keyframe and unscaled, constant coded geometry. WebM display dimensions can specify a different aspect ratio.

Use files with at most one video and one audio track. Use clear, progressive 8-bit 4:2:0 video, a keyframe at time zero, continuous audio and stable track properties. Even coded dimensions must be 16–2048 per axis and within the frame area limit. The nominal frame rate may be up to 120 fps. MP4 edits may align the first picture or trim AAC encoder delay and padding. Export a flattened movie before submitting cut footage. The plugin rejects unsupported trims, disabled tracks and invisible WebM blocks to avoid exposing hidden content.

Use finalized files. Fragmented MP4, encrypted media, extra tracks, changing resolutions, 10-bit video, WebM attachments, projections and container cropping are outside the tested subset.

| Video `profile` | File type | Video | Soundtrack when present |
| --- | --- | --- | --- |
| `webm-vp9` (default) | `video/webm` | VP9 | Opus |
| `mp4-h264` | `video/mp4` | H.264 | AAC-LC |
| `mp4-h265` | `video/mp4` | H.265 / HEVC | AAC-LC |

Use `{}` for the default. HEVC requires an explicit per-job `{"profile":"mp4-h265"}` and a compatible player and OS. It can be much slower to encode. No profile adds a silent track or drops a required soundtrack on decode failure. Set `video_only: true` to omit supported audio deliberately.

[Video options](schemas/video.json) include `max_width` and `max_height` (16–2048). The picture is rotated once and fitted to the box without upscaling, with square pixels and even rounding. MP4 supports right-angle rotation and non-square pixels. The track size, pixel spacing and AVC or HEVC aspect information must agree. `quality` ranges from 1 to 100 (default 70, higher requests finer quantization). `gop` is the keyframe interval in frames (1–300, default 48). Only VP9 accepts `effort` (0–2, default 0). Higher effort costs more CPU. No target file size is implied.

Standalone [audio](schemas/audio.json) conversion requires a recording without video. Its inputs remain AAC-LC, mono/stereo Opus, Vorbis, MP3, FLAC and PCM16 WAV. Accept mono or stereo at 8, 12, 16, 22.05, 24, 32, 44.1 or 48 kHz, subject to the codec. Processing uses signed 16-bit interleaved PCM after decoding and trimming. Channel count is preserved. FLAC and WAV preserve these PCM samples at source rate. Lossy outputs and video soundtracks use 48 kHz. Raw ADTS does not carry an MP4 edit list, so encoder priming may be audible as leading delay.

| Audio `format` | Container and codec | File type |
| --- | --- | --- |
| `opus` | Ogg Opus | `audio/ogg` |
| `mp3` | MPEG Layer III | `audio/mpeg` |
| `aac` | M4A with AAC-LC | `audio/mp4` |
| `flac` | Native FLAC | `audio/flac` |
| `wav` | RIFF/WAV PCM16 little-endian | `audio/wav` |

Only MP3 takes `bitrate_kbps`. Choose 96, 128 (default), 160, 192, 256 or 320. The encoder retains compressed frames for its bit reservoir and final delay information, so MP3 has an additional 16 MiB encoded size limit.

## Drawing a waveform

Request `{"bins":256}` for standalone audio. For video supply the exact `audio.track` returned by probe. [The envelope](schemas/envelope.json) has `track`, `sample_rate`, `samples` (sample frames per channel), `duration_us` rounded to the nearest microsecond, `bins`, `peak` and `rms`. Both arrays have one value per bin. Choose 1–8192 bins, up to the operator limit and the number of sample frames.

For `N` frames and `B` bins, bin `i` covers frames from `ceil(i*N/B)` up to but excluding `ceil((i+1)*N/B)`. Divide either boundary by the sample rate for seconds from the start. The last bin ends at `N`. Normalize each signed sample by 32768. Peak is the largest absolute value across all channels. RMS is the square root of the mean square over all samples and channels in the bin. Silence yields zero, opposite phases retain their energy and values stay within [0, 1]. The packet scan counts samples even when the file omits a total. A single decode pass streams PCM into the bins and verifies the count.

### Waveform input coverage

Compared with [RustChan’s processing reference](https://github.com/csd113/RustChan/blob/main/docs/media-capabilities.md#processing-reference), Transcode keeps its peak and RMS definitions instead of averaging channels first. The following additions support probe and waveform analysis at the rates above. Audio conversion and soundtrack encoding reject waveform-only tracks before writing. A caller can explicitly omit a soundtrack with `video_only`. A video waveform always requires the probed audio track index.

| Input | Supported subset and limits |
| --- | --- |
| MPEG-1 Layer I or II | Standalone MP1 and MP2, mono or stereo. The OxideAV Layer I decoder also handles Layer II. Reject layer changes, bad protected frames and MPEG-2 low-rate extensions. |
| WAV | Unsigned 8-bit, signed little-endian 24/32-bit and finite 32/64-bit IEEE float, mono or stereo. Extensible WAV requires matching valid and container depths, with a standard or unspecified channel mask. Analysis uses the common 16-bit scale. |
| Apple Lossless | Mono or stereo ALAC in MP4/M4A, including an MP4 soundtrack. OxideAV checks the container and WaveGraph decodes each packet into bounded planes. Its sample count must match the packet clock. No CAF reader. |
| Opus | Ogg or WebM, 48 kHz. Family 0 remains mono/stereo. Family 1 supports up to eight channels with every decoded channel represented once. Family 255 requires one coded stream. Mono/stereo mappings must be in order. Surround is waveform-only. No ambisonics or automatic downmix. |
| HE-AAC v1 | MP4/M4A with explicitly signalled double-rate SBR, a 1024-sample LC core, 2048 decoded samples per packet and continuous timing. Probe reports `he-aac`. Simple edits can remove priming and padding. No parametric stereo, complex edits or guaranteed detection of implicit in-band SBR. |

Speex and AC-3 remain unsupported. Ogg Speex lacks the explicit pre-skip used by this pipeline to align Opus, and the tested packet and granule counts did not establish an unambiguous trim. The evaluated OxideAV AC-3 decoder can conceal decode errors with silence without reporting them through the registry interface. Transcode has no FFmpeg fallback. The app decides whether to keep a validated original or show a placeholder.

## Operator controls

Use the plugin's **Settings and limits** panel or `rusthost-engine plugin settings rusthost-transcode --set limits.worker_threads=1`. RustHost persists choices under `plugins/rusthost-transcode/settings.toml` in its private data directory. Changes apply to subsequent jobs. Active work retains its snapshot.

| Setting | Default | Meaning |
| --- | --- | --- |
| `limits.max_concurrent_jobs` | 1 | Concurrent jobs, further bounded by app and host limits |
| `limits.worker_threads` | 2 | Codec worker budget per job. Serial stages use one, parallel stages use up to eight |
| `limits.job_timeout` | 10 min | Wall-clock allowance, shortened by any earlier caller deadline |
| `limits.max_job_output` | 512 MiB | Combined job file budget enforced during writing |
| `max_input_mib` | 128 | Input size in MiB, 1–512 |
| `max_duration_seconds` | 600 | Media playback length in seconds, 1–3600 |
| `max_pixels` | 2,073,600 | Source frame area, 256–2,073,600 pixels, before resizing |
| `max_waveform_bins` | 4096 | Maximum returned bin count, 1–8192 |

Start with one job and two workers. On a 16 GiB M2 Pro a four-second 640×360, 24 fps H.264/AAC clip took about 2.5–2.8 seconds at these defaults versus 3.1–3.4 with one worker. Four concurrent single-worker jobs completed in roughly 3.5 seconds together and used about 180 MiB aggregate sampled RSS. A single short 1080p conversion exceeded 200 MiB. These measurements depend on content and competing builds. Leave room for the host, its other apps and idle processes. A job can have two SDK threads and a dispatch thread in addition to codec workers. Serial decoding and the available picture tiles limit useful parallelism.

The 16×16 minimum and 1080p area ceiling bound picture and reference buffers. The input and one-hour duration ceilings bound file scans and sample counts. At most 8192 bins keep both arrays inside the 1 MiB protocol frame. Limits of 108,000 pictures, 250,000 packets, 4 MiB per packet and 256 packets or 16 MiB awaiting interleaving constrain decoder work and memory. Oversized or widely separated tracks can fail even below the file limit. These checks do not provide an OS memory sandbox.

## Privacy, failures and distribution

The plugin reads only approved job inputs. It creates a new file in private work storage, finalizes and inspects it, then publishes it without replacement using a hard link. Use job directories on the same filesystem with hard links enabled. The host commits successful files to app storage and cleans up after interrupted processes. Source files remain unchanged. Transcode rebuilds the output tracks with playback information, discarding source comments, location, device tags and other arbitrary metadata. It has no listener, telemetry or outgoing connections.

- For `unsupported-input`, check track count, encoding, timestamp continuity and container integrity. For `invalid-arguments`, check the operation schema, profile-specific options and track selection.
- For `limit-exceeded`, inspect the duration, frame area, file size and output budget. A resize cannot lower the cost of decoding the original. For `queue-full`, wait for capacity before submitting again.
- On cancellation or timeout, a codec call may finish its current frame before returning. RustHost can terminate an unresponsive process after five seconds. Never treat a partial file as a result. If unavailable, check installation, enablement, compatibility and the app's grant.

The plugin source uses the [MIT license](LICENSE). [Third-party notices](licenses/THIRD-PARTY.txt) list exact dependency versions, source identifiers, license choices and texts. Review codec patent and distribution obligations separately for the intended use and jurisdictions, particularly H.264, HEVC, AAC and MPEG audio. The notices include the MPL-2.0 text and exact source links for the unmodified WaveGraph crates. Distribution approval remains open.
