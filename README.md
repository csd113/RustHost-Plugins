# RustHost-Plugins

Official, optional plugins for [RustHost](https://github.com/csd113/RustHost). Each is a separate native executable that adds one specialized capability without adding its dependencies to the RustHost core.

> **In development.** Arti, Image and Transcode are available for local testing. The other six plugins are scaffolds. No official package or signed catalogue has been published.

## Plugins

| Plugin | Purpose | Issue | Status |
| --- | --- | --- | --- |
| [rusthost-acme](rusthost-acme/README.md) | Automatic TLS certificate issuance and renewal | [#1](https://github.com/csd113/RustHost-Plugins/issues/1) | Not implemented |
| [rusthost-backup](rusthost-backup/README.md) | Backup, verification and restore | [#2](https://github.com/csd113/RustHost-Plugins/issues/2) | Not implemented |
| [rusthost-dashboard](rusthost-dashboard/README.md) | Native desktop dashboard | [#3](https://github.com/csd113/RustHost-Plugins/issues/3) | Not implemented |
| [rusthost-transcode](rusthost-transcode/README.md) | Local video and audio conversion, inspection and waveforms with OxideAV | [#4](https://github.com/csd113/RustHost-Plugins/issues/4) | Implemented, not released |
| [rusthost-security](rusthost-security/README.md) | CAPTCHA and advanced authentication | [#5](https://github.com/csd113/RustHost-Plugins/issues/5) | Not implemented |
| [rusthost-image](rusthost-image/README.md) | Pure-Rust still-image processing and WebP | [#6](https://github.com/csd113/RustHost-Plugins/issues/6) | Implemented, not released |
| [rusthost-email](rusthost-email/README.md) | SMTP and transactional email | [#7](https://github.com/csd113/RustHost-Plugins/issues/7) | Not implemented |
| [rusthost-rustwave](rusthost-rustwave/README.md) | RustWave audio/AFSK and Bluetooth mesh integration | [#8](https://github.com/csd113/RustHost-Plugins/issues/8) | Not implemented |
| [rusthost-arti](rusthost-arti/README.md) | Tor onion-service hosting via Arti | [#9](https://github.com/csd113/RustHost-Plugins/issues/9) | Implemented, not released |

## What stays in RustHost

Static hosting, HTTP/HTTPS serving, SQLite, the standard application runtime and basic authentication are part of RustHost core. They work without any plugin, and plugins do not duplicate them.

[Arti](rusthost-arti/README.md) provides [opt-in Tor hosting](https://github.com/csd113/RustHost/issues/68). [Image](rusthost-image/README.md) uses pure-Rust codecs. [Transcode](rusthost-transcode/README.md) embeds OxideAV. FFmpeg and ffprobe are development references only.

The SDK, installer reader and packer use the same pinned revision of the [RustHost plugin platform](https://github.com/csd113/RustHost/blob/4a75a9986646f03f6d1a6bff6891531e6662c7a3/docs/architecture/application-and-plugin-platform.md). All three implementations use package format 1 and protocol 1.

## Installing and updating one plugin

Arti, Image and Transcode each start at 0.1.0. CI checks Linux and macOS on x86-64 and ARM64, plus Windows x86-64 MSVC. **No release target is enabled.** A CI target alone does not promise an installable package. The current engine alpha has no built-in official signing key. Use the plugin READMEs for local testing.

Once an engine trusts the publisher and a signed catalogue is available, use that catalogue to select by plugin ID, compatible version, protocol and exact native target. For example, to review and install Image and later request an update for Image alone, run these commands on the intended instance.

```sh
rusthost-engine source list
rusthost-engine plugin check-updates --source official
rusthost-engine plugin available
rusthost-engine plugin install rusthost-image --source official
rusthost-engine plugin show rusthost-image
rusthost-engine plugin check-updates --source official
rusthost-engine plugin update rusthost-image
```

Checks and changes are operator initiated. Review the publisher, requested permissions and dependencies before approving. A new signing key requires confirmation for that source. Each plugin has its own tag and [release assets](https://github.com/csd113/RustHost-Plugins/releases). GitHub release order is irrelevant to selection.

For a signed offline file, compare its SHA-256 and size with a trusted receipt. Inspect it with `rusthost-engine package inspect FILE.rhp`, then use `rusthost-engine plugin install FILE.rhp` and confirm the full public key from an independent channel. Inspection alone does not authenticate it. Native programs run with the host account's privileges.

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
