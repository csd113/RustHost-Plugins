# RustHost-Plugins

Official, optional plugins for [RustHost](https://github.com/csd113/RustHost). Each owns its dependencies independently of the RustHost core. General uses a portable WebAssembly component. The other installable plugins use native executables.

> **In development.** Arti, Backup, Image, Transcode, Search, Documents and General are available for local testing. The other plugins are scaffolds. Check [Releases](https://github.com/csd113/RustHost-Plugins/releases) for published versions.

## Portable WebAssembly plugins

[General](rusthost-general/README.md) uses one `wasm32-wasip2` package with the [RustHost 1.0 plugin interface](https://github.com/csd113/RustHost/blob/42a095bd52fe70e50c4fbee92ea3d3578c59cbc5/docs/rhp-agent-guide.md). Compatible engines run the component under memory, time and host-call limits. File access uses approved job slots and secure randomness needs a host grant. Native plugins retain platform-specific packages for system integration and specialized workloads.

## Plugins

| Plugin | Purpose | Issue | Status |
| --- | --- | --- | --- |
| [rusthost-acme](rusthost-acme/README.md) | Automatic TLS certificate issuance and renewal | [#1](https://github.com/csd113/RustHost-Plugins/issues/1) | Not implemented |
| [rusthost-backup](rusthost-backup/README.md) | Backup, verification and restore | [#2](https://github.com/csd113/RustHost-Plugins/issues/2) | Implemented |
| [rusthost-dashboard](rusthost-dashboard/README.md) | Native desktop dashboard | [#3](https://github.com/csd113/RustHost-Plugins/issues/3) | Not implemented |
| [rusthost-transcode](rusthost-transcode/README.md) | Local video and audio conversion, inspection and waveforms with OxideAV | [#4](https://github.com/csd113/RustHost-Plugins/issues/4) | Implemented |
| [rusthost-security](rusthost-security/README.md) | CAPTCHA and advanced authentication | [#5](https://github.com/csd113/RustHost-Plugins/issues/5) | Not implemented |
| [rusthost-image](rusthost-image/README.md) | Pure-Rust still-image processing and WebP | [#6](https://github.com/csd113/RustHost-Plugins/issues/6) | Implemented |
| [rusthost-email](rusthost-email/README.md) | SMTP and transactional email | [#7](https://github.com/csd113/RustHost-Plugins/issues/7) | Not implemented |
| [rusthost-rustwave](rusthost-rustwave/README.md) | RustWave audio/AFSK and Bluetooth mesh integration | [#8](https://github.com/csd113/RustHost-Plugins/issues/8) | Not implemented |
| [rusthost-arti](rusthost-arti/README.md) | Tor onion-service hosting via Arti | [#9](https://github.com/csd113/RustHost-Plugins/issues/9) | Implemented |
| [rusthost-search](rusthost-search/README.md) | Private full-text search for applications | [#10](https://github.com/csd113/RustHost-Plugins/issues/10) | Implemented |
| [rusthost-documents](rusthost-documents/README.md) | Safe Markdown previews, PDF to Markdown, page previews, text extraction and PDF creation | [#11](https://github.com/csd113/RustHost-Plugins/issues/11) | Implemented |
| [rusthost-general](rusthost-general/README.md) | Portable validation, data, text and computation utilities | [#25](https://github.com/csd113/RustHost-Plugins/issues/25) | Portable WASM 0.1.0, Apple Silicon trial |

## What stays in RustHost

Static hosting, HTTP/HTTPS serving, SQLite, the standard application runtime and basic authentication are part of RustHost core. They work without any plugin, and plugins do not duplicate them.

[Arti](rusthost-arti/README.md) provides [opt-in Tor hosting](https://github.com/csd113/RustHost/issues/68). [Image](rusthost-image/README.md) uses pure-Rust codecs. [Transcode](rusthost-transcode/README.md) embeds OxideAV. [Search](rusthost-search/README.md) embeds Tantivy. [Documents](rusthost-documents/README.md) uses pure-Rust PDF libraries. FFmpeg and ffprobe are development references only.

For native plugins, the SDK, installer reader and packer use the same pinned revision of the [RustHost plugin platform](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/docs/architecture/application-and-plugin-platform.md). All six native implementations use package format 1 and protocol 1.

## Installing and updating one plugin

The current package versions are Arti 0.1.2, Backup 0.1.0, Image 0.1.0 and Transcode 0.1.0. Search 0.1.0 and Documents 0.1.0 are not configured for release yet. CI checks Linux and macOS on x86-64 and ARM64, plus Windows x86-64 MSVC. These five targets are configured for independent releases of Arti, Backup, Image and Transcode. The latest stable immutable GitHub release carries the catalogue for all plugins. Until the first publication, use the plugin READMEs for local testing.

RustHost selects compatible stable versions by plugin ID, protocol and either an exact native target or a supported component target. For example, to review and install Image and later request an update for Image alone, run these commands on the intended instance.

```sh
rusthost-engine source list
rusthost-engine plugin check-updates --source official
rusthost-engine plugin available
rusthost-engine plugin install rusthost-image --source official
rusthost-engine plugin show rusthost-image
rusthost-engine plugin check-updates --source official
rusthost-engine plugin update rusthost-image
```

Checks and changes are operator initiated. Review the publisher, requested permissions and dependencies before approving. Each plugin has its own tag and [release assets](https://github.com/csd113/RustHost-Plugins/releases). The engine checks the pinned GitHub repository and Actions publisher, immutable release metadata, package size and SHA-256. Custom catalogues still require publisher signatures.

For an offline file, verify its origin and SHA-256 separately before running `rusthost-engine package inspect FILE.rhp`. A local copy has no managed GitHub provenance. Only use `rusthost-engine plugin install FILE.rhp --trust-unverified` for an unsigned file you independently trust. Native programs run with the host account’s privileges.

## Development

Each plugin is a separate Cargo workspace with its own `Cargo.toml` and `Cargo.lock`. The root workspace builds only the private [release verifier](.github/release-check). All workspaces reuse the repository’s pinned Rust toolchain and `target/` directory. CI checks each plugin’s lint policy and build profile against the root manifest.

Run Cargo inside a plugin directory or specify its manifest from the repository root. For example, to update Image and test its new lockfile, run

```bash
cargo update --manifest-path rusthost-image/Cargo.toml
cargo test --locked --manifest-path rusthost-image/Cargo.toml --all-features
```

Review the [third-party notices](.github/RELEASING.md#maintaining-third-party-notices) when dependencies change. To run formatting, default-feature checks, strict Clippy and tests across the release verifier and every plugin in sequence, run

```bash
.github/scripts/check.sh
```

## Continuous integration

A pull request validates plugins with changed code, dependencies or local inputs. Shared build settings affect every plugin. Documentation alone skips plugin builds unless Rust code refers to it. Unknown or ambiguous lockfile entries select every plugin without caching. The selector needs Git, Cargo, Node.js and jq.

```bash
.github/scripts/affected.sh --base origin/main
```

The required check also runs workflow and permission checks, rehearses two releases offline and checks the catalogue with RustHost’s package reader. These checks run even with an empty plugin matrix. A manual run has a separate result.

CI checks each selected plugin on Linux x86-64 and every target in either list below. Only `release-targets` enables packaging. This example shows the two lists in a plugin's `Cargo.toml`.

```toml
[package.metadata.ci]
check-targets = ["x86_64-pc-windows-msvc"]
release-targets = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"]
```

Available targets are in [targets.json](.github/scripts/targets.json). The [release guide](.github/RELEASING.md) describes the independent `.rhp` builds, one owner review per tag and GitHub release attestations.

## License

[MIT](LICENSE)
