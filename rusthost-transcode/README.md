# rusthost-transcode

The third reference plugin, after [Arti](../rusthost-arti/README.md) and [Image](../rusthost-image/README.md), will inspect and transcode video and audio.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#4](https://github.com/csd113/RustHost-Plugins/issues/4)

## Planned scope

- Video and audio inspection
- Bounded conversion jobs, starting with WebM containing VP9 video and Opus audio
- Progress, cancellation and clean handling of failed jobs

## Boundaries

- Still-image conversion, resizing, compression and metadata removal belong to [rusthost-image](../rusthost-image/README.md).
- The plan is to embed OxideAV after validating codec support, playback, resource use, platform builds and licensing under [#4](https://github.com/csd113/RustHost-Plugins/issues/4). Report any gap for review before changing the backend.
- FFmpeg and ffprobe may serve as development references only. Neither is bundled or required at runtime. Visitors cannot supply arbitrary commands or codec flags.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
