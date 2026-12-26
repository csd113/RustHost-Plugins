# RustHost-Plugins

Official, optional plugins for [RustHost](https://github.com/csd113/RustHost). Each is a separate native executable that adds one specialized capability without adding its dependencies to the RustHost core.

> **In development.** Transcode supports local installation and testing. This branch has no official packages or signed catalogue.

## Plugins

| Plugin | Purpose | Issue | Status |
| --- | --- | --- | --- |
| [rusthost-acme](rusthost-acme/README.md) | Automatic TLS certificate issuance and renewal | [#1](https://github.com/csd113/RustHost-Plugins/issues/1) | Not implemented |
| [rusthost-backup](rusthost-backup/README.md) | Backup, verification and restore | [#2](https://github.com/csd113/RustHost-Plugins/issues/2) | Not implemented |
| [rusthost-dashboard](rusthost-dashboard/README.md) | Native desktop dashboard | [#3](https://github.com/csd113/RustHost-Plugins/issues/3) | Not implemented |
| [rusthost-transcode](rusthost-transcode/README.md) | Local video and audio conversion, inspection and waveforms with OxideAV | [#4](https://github.com/csd113/RustHost-Plugins/issues/4) | Development build |
| [rusthost-security](rusthost-security/README.md) | CAPTCHA and advanced authentication | [#5](https://github.com/csd113/RustHost-Plugins/issues/5) | Not implemented |
| [rusthost-image](rusthost-image/README.md) | Still-image processing and WebP | [#6](https://github.com/csd113/RustHost-Plugins/issues/6) | Not implemented |
| [rusthost-email](rusthost-email/README.md) | SMTP and transactional email | [#7](https://github.com/csd113/RustHost-Plugins/issues/7) | Not implemented |
| [rusthost-rustwave](rusthost-rustwave/README.md) | RustWave audio/AFSK and Bluetooth mesh integration | [#8](https://github.com/csd113/RustHost-Plugins/issues/8) | Not implemented |

## What stays in RustHost

Static hosting, HTTP/HTTPS serving, Tor/Arti, SQLite, the standard application runtime and basic authentication are part of RustHost core. They work without any plugin, and plugins do not duplicate them.

Plugins use the shared [RustHost plugin platform](https://github.com/csd113/RustHost/blob/7d619cae688b45a8e50ebcba2d23243bb8467ac9/docs/architecture/application-and-plugin-platform.md). The workspace pins the SDK, package reader and packer to the same engine revision.

## Independent plugins

- **Builds:** each plugin is its own Cargo package and can be built alone.
- **Versions:** each plugin sets its own version in its `Cargo.toml`, starting at 0.1.0.
- **Releases:** each plugin will have its own release tags and assets. Updating one will not require a new RustHost release or a release of another plugin.
- Each plugin documents its protocol compatibility and tested platforms. See the [release and integrity checks](.github/RELEASING.md) for the publication requirements.

## Development

The workspace shares one `Cargo.lock`, a lint policy, the pinned Rust toolchain, the plugin SDK and release tooling. Other dependencies belong to the plugin that needs them.

```bash
cargo check --locked -p rusthost-image
```

```bash
cargo fmt --all --check
```

```bash
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
```

## License

[MIT](LICENSE)
