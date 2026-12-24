# rusthost-transcode

Planned plugin for video and audio inspection and transcoding with FFmpeg and ffprobe. It is the first reference plugin for RustHost.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#4](https://github.com/csd113/RustHost-Plugins/issues/4)

## Planned scope

- Video and audio inspection
- Bounded conversion jobs, starting with WebM/VP9 output
- Progress, cancellation and clean handling of failed jobs

## Boundaries

- Still-image conversion, resizing, compression and metadata removal belong to [rusthost-image](../rusthost-image/README.md).
- Visitors can never supply arbitrary FFmpeg commands.
- FFmpeg is not part of RustHost core. Its codec support and license obligations will be documented with the packaged plugin.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
