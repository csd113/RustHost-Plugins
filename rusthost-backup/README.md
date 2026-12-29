# RustHost Backup & Restore

Creates, lists, inspects, verifies and restores backups of the site in one RustHost data folder: a static website, or an installed `.rha` application with its SQLite database, uploads and settings.

This is the `rusthost-backup` 0.1.0 plugin for [issue 2](https://github.com/csd113/RustHost-Plugins/issues/2). It uses the SDK from [RustHost 4a75a998](https://github.com/csd113/RustHost/tree/4a75a9986646f03f6d1a6bff6891531e6662c7a3) and plugin protocol 1. It is tested on macOS ARM64. Linux uses the same code but has not been run. The Windows parts have not been compiled yet. There is no release.

Only an operator can call it. Applications, visitors and other plugins cannot. It makes no network connections, sends no telemetry and never runs on its own.

## Install

Build and package it, then install the file on the instance whose data folder is `data`.

```sh
cargo build --release --locked -p rusthost-backup
rusthost-pack plugin --manifest rusthost-backup/plugin.toml \
  --binary target/release/rusthost-backup --target aarch64-apple-darwin --out ./dist
rusthost-engine plugin install ./dist/rusthost-backup-0.1.0-aarch64-apple-darwin.rhp \
  --trust-unverified --data-dir data
```

## Use

Every operation goes through the engine's `plugin call`. Jobs show progress. Stop one with Ctrl-C or `rusthost-engine job cancel NUMBER`.

```sh
rusthost-engine plugin call rusthost-backup.status --data-dir data
rusthost-engine plugin call rusthost-backup.create --data-dir data
rusthost-engine plugin call rusthost-backup.list --data-dir data
rusthost-engine plugin call rusthost-backup.verify --args '{"archive":"NAME.tar"}' --data-dir data
```

| Operation | Arguments | RustHost may run |
| --- | --- | --- |
| `status` | | Yes |
| `list` | | Yes |
| `inspect` shows the description only, unverified | `archive` | Yes |
| `create` | `target`, `include` | Yes, except with `onion-identity` |
| `verify` checks every SHA-256 digest | `archive` | Yes |
| `preview` verifies and shows what a restore replaces | `archive`, `include` | Yes |
| `restore` | `archive`, `include`, `confirm` | No |
| `recover` ends an interrupted restore | | No |

`target` is `site` by default: the current site and, for an application, its data. The ID of an application selects its data alone, also after the application was removed.

### Restore

1. Run `preview`. It lists the current data that would be replaced, the publisher and plugins of the application, and a `confirmation` code.
2. Stop RustHost.
3. Run `restore` with the code. It is needed only if something would be replaced, and is valid only for this archive, these options and this current application.

```sh
rusthost-engine plugin call rusthost-backup.preview --args '{"archive":"NAME.tar"}' --data-dir data
rusthost-engine plugin call rusthost-backup.restore \
  --args '{"archive":"NAME.tar","confirm":"CODE"}' --data-dir data
```

The plugin unpacks and checks everything next to the live data first. An error, a cancellation or a full disk up to that point changes nothing. Then it exchanges the folders. If that fails, it puts the old ones back. If the process is killed during the exchange, the site answers 503 until you run `recover` with RustHost stopped, which restores the old state.

Replaced data is never deleted. The answer names its folder, `backups/replaced-TIME`. Delete it yourself when you no longer need it. Data of other applications is not touched.

To move to another computer, install RustHost and this plugin there, copy the archive into `backups` in the data folder, and restore. Install the plugins that `missing_plugins` names. RustHost checks the application, its approval and its publisher again when it starts.

## What is in an archive

| Always | Only with `include` | Never |
| --- | --- | --- |
| Files of the site | `app-secrets`: `secrets.toml` of the application | Plugin and server programs |
| Consistent copy of the database | `tls`: development certificate, and the one in `[tls.manual_cert]` | Caches, logs, jobs, build output of RustHost |
| Uploads that the database knows | `onion-identity`: state of the Arti plugin without its cache | Administrator account, secrets of plugins |
| Owner, settings and approval of the application | | State of other plugins |
| `settings.toml` and the settings of other plugins | | Links and special files |
| IDs and versions of installed plugins | | Empty folders |

A restore leaves the server and plugin settings, TLS and onion identity alone unless you list `settings`, `tls` or `onion-identity` in its own `include`. Settings of plugins that are not installed are skipped. If an archive has no application secrets, the current ones stay.

A site file with several names on disk (hard links) counts as a link, because RustHost does not serve it. `create` reports how many were left out, and refuses an application that has any.

**Archives are not encrypted.** They hold everything your users stored, and with `include` also private keys. Whoever has the onion identity can impersonate the onion service. Checksums detect damage, not a deliberate change, so restore only archives you trust.

### Format

An archive is a plain `.tar` with mode 0600. `backup.json` comes first and has `"format": 1`. Files follow in byte order of their names, laid out as in the data folder, and `SHA256SUMS` is last. Without the plugin, `tar xf` and `sha256sum -c SHA256SUMS` work.

Reading and writing use one 256 KiB buffer and keep no list of files in memory, so memory use does not grow with the size of a file.

## Where archives go

By default in `backups` in the data folder. It is private, never served, and stays when the plugin and its data are deleted. Keep a copy on another disk. To write there directly, choose an existing absolute folder outside the data folder.

```sh
rusthost-engine plugin settings rusthost-backup --set destination=/Volumes/Backup/rusthost --data-dir data
```

Use a folder that only you can read. Copy or delete archives as ordinary files. The plugin never deletes one.

## Troubleshooting

| Message | What to do |
| --- | --- |
| `stop RustHost first` | Stop the server. The same command then works without it |
| `a restore was interrupted` | Stop RustHost and call `recover` |
| `a file changed while it was read` | Try again when nobody edits the site |
| `uploads are missing or are being deleted` | Try again. If it stays, an upload is missing from the data folder |
| `do not match what the operator approved` | The application's files were changed. Back up its data alone with its ID as `target` |
| `belongs to another publisher` | Move the current `app-data/ID` folder away yourself if you are sure |
| `not enough free disk space` | A restore needs the size of the archive in the data folder. Windows reports a full disk only when it is reached |
| `cancelled` or timed out after 6 hours | Raise the limit with `plugin settings rusthost-backup --set limits.job_timeout="12 h"` |

A killed job can leave unfinished files in the plugin's state folder. The next `create`, `restore` or `recover` removes its own.

## What RustHost still has to provide

The plugin works with today's engine and changes nothing in it. These points need engine work, each as its own decision.

1. **A snapshot and restore service.** The platform document plans one, but protocol 1 has none. So the plugin reads the data layout itself, and a restore needs a stopped server. With a service, RustHost could pause the application and exchange its data while running.
2. **A restore state in the application journal.** Until then, the plugin closes a site during the exchange with a deployment record that RustHost cannot read. That is documented to fail closed, but RustHost cannot say that a restore is the cause.
3. **The path of the settings file.** A plugin is not told about `--config`. With another path, the site folder and certificate from `settings.toml` in the data folder count.
4. **The engine version in the greeting.** Archives cannot record it, and the plugin cannot compare it.
5. **Plugin operations in the console and administration page.** They show this plugin's settings and jobs, but only the command line can start a backup.

## Development

```sh
cargo clippy --locked -p rusthost-backup --all-targets --all-features -- \
  -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked -p rusthost-backup
```

The tests drive the real program on synthetic data folders. A release also needs release targets and a reviewed `licenses/THIRD-PARTY.txt`.
