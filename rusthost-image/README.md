# rusthost-image

Planned plugin for still-image processing, including WebP conversion.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#6](https://github.com/csd113/RustHost-Plugins/issues/6)

## Planned scope

- Image inspection and JPEG/PNG to WebP conversion
- Resizing, thumbnails and compression
- Removal of EXIF, GPS and other identifying metadata

## Boundaries

- Video and audio belong to [rusthost-transcode](../rusthost-transcode/README.md). The two plugins stay separate, and image codecs and processing must be pure Rust, with no native codec bindings or external codec executables.
- Source images are preserved unless the application explicitly asks to replace them.
- Input size, decoding work and output will be bounded.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. The scaffold depends on the shared RustHost plugin SDK pinned in the workspace manifest. Use the [approved protocol](https://github.com/csd113/RustHost/issues/62); supported platforms and operations will be documented after implementation. Release targets remain undeclared.
