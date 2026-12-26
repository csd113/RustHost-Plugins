# rusthost-image

The second reference plugin, after [Arti](../rusthost-arti/README.md) and before [Transcode](../rusthost-transcode/README.md), will process still images and convert them to WebP.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#6](https://github.com/csd113/RustHost-Plugins/issues/6)

## Planned scope

- Image inspection and JPEG/PNG to WebP conversion
- Resizing, thumbnails and compression
- Removal of EXIF, GPS and other identifying metadata

## Boundaries

- Image requires pure-Rust codecs and processing throughout. Native codec bindings, external codec executables and FFmpeg are excluded. This requirement is specific to Image.
- Video and audio belong to [rusthost-transcode](../rusthost-transcode/README.md).
- Source images are preserved unless the application explicitly asks to replace them.
- Input size, decoding work and output will be bounded.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
