# RustHost-Plugins

Official, optional plugins for [RustHost](https://github.com/csd113/RustHost). Each is a separate native executable that adds one specialized capability without adding its dependencies to the RustHost core.

> **Status:** scaffolding only. No plugin works yet and there are no releases. Each binary currently prints a "not implemented" message and exits with an error.

## Plugins

| Plugin | Planned purpose | Issue | Status |
| --- | --- | --- | --- |
| [rusthost-acme](rusthost-acme/README.md) | Automatic TLS certificate issuance and renewal | [#1](https://github.com/csd113/RustHost-Plugins/issues/1) | Not implemented |
| [rusthost-backup](rusthost-backup/README.md) | Backup, verification and restore | [#2](https://github.com/csd113/RustHost-Plugins/issues/2) | Not implemented |
| [rusthost-dashboard](rusthost-dashboard/README.md) | Native desktop dashboard | [#3](https://github.com/csd113/RustHost-Plugins/issues/3) | Not implemented |
| [rusthost-transcode](rusthost-transcode/README.md) | Video and audio transcoding via FFmpeg | [#4](https://github.com/csd113/RustHost-Plugins/issues/4) | Not implemented |
| [rusthost-security](rusthost-security/README.md) | CAPTCHA and advanced authentication | [#5](https://github.com/csd113/RustHost-Plugins/issues/5) | Not implemented |
| [rusthost-image](rusthost-image/README.md) | Still-image processing and WebP | [#6](https://github.com/csd113/RustHost-Plugins/issues/6) | Not implemented |
| [rusthost-email](rusthost-email/README.md) | SMTP and transactional email | [#7](https://github.com/csd113/RustHost-Plugins/issues/7) | Not implemented |
| [rusthost-rustwave](rusthost-rustwave/README.md) | RustWave audio/AFSK and Bluetooth mesh integration | [#8](https://github.com/csd113/RustHost-Plugins/issues/8) | Not implemented |
| [rusthost-arti](rusthost-arti/README.md) | Tor onion-service hosting via Arti | [#9](https://github.com/csd113/RustHost-Plugins/issues/9) | Not implemented |

## What stays in RustHost

Static hosting, HTTP/HTTPS serving, SQLite, the standard application runtime and basic authentication are part of RustHost core. They work without any plugin, and plugins do not duplicate them.

Tor/Arti is still built into core today. It is planned to move to [rusthost-arti](rusthost-arti/README.md): [#9](https://github.com/csd113/RustHost-Plugins/issues/9) implements independent Tor hosting, and [csd113/RustHost#68](https://github.com/csd113/RustHost/issues/68) handles extracting it from core and first-run integration.

Plugins will use the shared, versioned plugin protocol tracked in [csd113/RustHost#62](https://github.com/csd113/RustHost/issues/62). That specification is not final, so this repository defines no protocol, manifest or API of its own.

## Independent plugins

- **Builds:** each plugin is its own Cargo package and can be built alone.
- **Versions:** each plugin sets its own version in its `Cargo.toml`, starting at 0.1.0.
- **Releases:** each plugin will have its own release tags and assets. Updating one will not require a new RustHost release or a release of another plugin.
- **Compatibility:** each plugin will document the plugin protocol versions and platforms it supports. None are declared yet.

## Development

The workspace shares one `Cargo.lock`, the lint policy and the pinned Rust toolchain. Everything else, including dependencies, belongs to the plugin that needs it.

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

A pull request validates only the plugins it affects: those with changed files, changed dependencies in `Cargo.lock`, or a changed workspace crate they depend on. Shared build configuration affects every plugin, and documentation alone affects none. To see what would run:

```bash
.github/scripts/affected.sh --base origin/main
```

Linux x86-64 is always used. A plugin with platform-specific code or dependencies lists further native checks in its own `Cargo.toml`, along with the platforms it is released for:

```toml
[package.metadata.ci]
check-targets = ["x86_64-pc-windows-msvc"]
release-targets = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"]
```

Available targets are in [targets.json](.github/scripts/targets.json). A plugin without `release-targets` cannot be released. Release tags are named `<package>-v<version>`, such as `rusthost-acme-v0.1.0`.

## License

[MIT](LICENSE)
