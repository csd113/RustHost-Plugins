# RustHost-Plugins

Official, optional plugins for [RustHost](https://github.com/csd113/RustHost). Each is a separate native executable that adds one specialized capability without adding its dependencies to the RustHost core.

> **Status:** [rusthost-arti](rusthost-arti/README.md) works with RustHost's engine alpha. The other plugins are scaffolds that print a "not implemented" message and exit with an error. There are no releases yet.

## Plugins

| Plugin | Purpose | Issue | Status |
| --- | --- | --- | --- |
| [rusthost-acme](rusthost-acme/README.md) | Automatic TLS certificate issuance and renewal | [#1](https://github.com/csd113/RustHost-Plugins/issues/1) | Not implemented |
| [rusthost-backup](rusthost-backup/README.md) | Backup, verification and restore | [#2](https://github.com/csd113/RustHost-Plugins/issues/2) | Not implemented |
| [rusthost-dashboard](rusthost-dashboard/README.md) | Native desktop dashboard | [#3](https://github.com/csd113/RustHost-Plugins/issues/3) | Not implemented |
| [rusthost-transcode](rusthost-transcode/README.md) | Video and audio transcoding with an embedded media pipeline | [#4](https://github.com/csd113/RustHost-Plugins/issues/4) | Not implemented |
| [rusthost-security](rusthost-security/README.md) | CAPTCHA and advanced authentication | [#5](https://github.com/csd113/RustHost-Plugins/issues/5) | Not implemented |
| [rusthost-image](rusthost-image/README.md) | Pure-Rust still-image processing and WebP | [#6](https://github.com/csd113/RustHost-Plugins/issues/6) | Not implemented |
| [rusthost-email](rusthost-email/README.md) | SMTP and transactional email | [#7](https://github.com/csd113/RustHost-Plugins/issues/7) | Not implemented |
| [rusthost-rustwave](rusthost-rustwave/README.md) | RustWave audio/AFSK and Bluetooth mesh integration | [#8](https://github.com/csd113/RustHost-Plugins/issues/8) | Not implemented |
| [rusthost-arti](rusthost-arti/README.md) | Tor onion-service hosting via Arti | [#9](https://github.com/csd113/RustHost-Plugins/issues/9) | Implemented, not released |

## What stays in RustHost

Static hosting, HTTP/HTTPS serving, SQLite, the standard application runtime and basic authentication are part of RustHost core. They work without any plugin, and plugins do not duplicate them.

[Arti](rusthost-arti/README.md) is the first reference plugin. It provides Tor hosting outside core as a first-class, [opt-in installation](https://github.com/csd113/RustHost/issues/68). [Image](rusthost-image/README.md) follows second and [Transcode](rusthost-transcode/README.md) third. The Transcode plan calls for embedded OxideAV subject to validation, with FFmpeg only as a development reference.

Plugins use the shared, versioned plugin protocol and SDK from [csd113/RustHost#62](https://github.com/csd113/RustHost/issues/62). This repository defines no protocol, manifest format or API of its own.

## Independent plugins

- **Builds:** each plugin is its own Cargo package and can be built alone.
- **Versions:** each plugin sets its own version in its `Cargo.toml`, starting at 0.1.0.
- **Releases:** each plugin will have its own release tags and assets. Updating one will not require a new RustHost release or a release of another plugin.
- **Compatibility:** each plugin documents the plugin protocol versions and platforms it supports.

## Development

The workspace shares one `Cargo.lock`, the lint policy and the pinned Rust toolchain. Each plugin owns its dependencies. The private [release verifier](.github/release-check) uses the same package reader as RustHost and is never linked into a plugin.

```bash
cargo check --locked -p rusthost-image
```

```bash
cargo fmt --all --check
```

```bash
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
```

## Continuous integration

A pull request validates plugins with changed code, dependencies or local inputs. Shared build settings affect every plugin. Documentation alone skips plugin builds unless Rust code refers to it. Unknown or ambiguous lockfile entries select every plugin without caching. The selector needs Git, Cargo, Node.js and jq.

```bash
.github/scripts/affected.sh --base origin/main
```

The required check also runs workflow and permission checks, tests the release scripts with a disposable key and verifies any committed catalogue. These checks run even with an empty plugin matrix. A manual run has a separate result.

CI checks each selected plugin on Linux x86-64 and every target in either list below. Only `release-targets` enables packaging. This example shows the two lists in a plugin's `Cargo.toml`.

```toml
[package.metadata.ci]
check-targets = ["x86_64-pc-windows-msvc"]
release-targets = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"]
```

Available targets are in [targets.json](.github/scripts/targets.json). **Official publication is disabled.** No plugin declares `release-targets`. The [release guide](.github/RELEASING.md) describes the independent `.rhp` builds, signing approvals, owner setup and catalogue handoff.

## License

[MIT](LICENSE)
