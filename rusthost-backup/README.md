# RustHost Backup & Restore

Creates, lists, inspects, verifies and restores backups of the site in one RustHost data folder: a static website, or an installed `.rha` application with its SQLite database, uploads and settings.

This is the `rusthost-backup` 0.1.0 plugin for [issue 2](https://github.com/csd113/RustHost-Plugins/issues/2). It uses the SDK from [RustHost 19e35bfa](https://github.com/csd113/RustHost/tree/19e35bfa4c03722e05f3eafe1b7f02128082e3d5) and plugin protocol 1. It is tested on macOS ARM64. Linux uses the same code but has not been run. The Windows parts have not been compiled yet. There is no release.

**Command line only.** Every operation is a `rusthost-engine plugin call`. The Backup & Restore menu in the console that issue 2 asks for does not exist yet, because RustHost has no place for it.

Only an operator can call the plugin. Applications, visitors and other plugins cannot. It makes no network connections, sends no telemetry and never runs on its own.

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

Jobs show progress. Stop one with Ctrl-C or `rusthost-engine job cancel NUMBER`.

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
| `verify` checks every SHA-256 digest and required entries | `archive` | Yes |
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

The plugin first checks that every part has a place of its own inside the data folder. Restore and recovery refuse links anywhere in the exchange paths. The plugin unpacks and checks everything next to the live data. It synchronizes the staged files and, on Unix, their directories before exchanging the folders. An error, cancellation or full disk up to that point leaves the live data unchanged.

If the exchange fails before activation, the plugin puts the old data back. If the process stops during the exchange, the site answers 503 until you run `recover` with RustHost stopped. If a message says the restored data is active, check `status` before taking further action. Run `recover` if a journal remains. Recovery keeps a completed restore and rolls back an incomplete one.

Replaced data is never deleted. The answer names its folder, `backups/replaced-TIME` in the data folder, which is laid out like the data folder. The record of the application from before is in it as `runtime/app/deployment.toml`, written before the restored data counts. Delete the folder yourself when you no longer need it. Data of other applications is not touched.

#### Keep RustHost stopped

`restore`, `recover` and a `create` with `onion-identity` refuse to run while RustHost does. They look at the start, again right before the first change, and again before the restored data counts. For a backup of the onion identity, they look before each of its files and before the archive gets its name. If RustHost was started during the exchange, the plugin moves nothing more and leaves the site closed for `recover`.

The command line holds RustHost's own lock, `runtime/instance.lock`, during a call to a stopped instance, so no server can start until the call ends. If nobody holds the lock, the plugin takes it. One gap is left: protocol 1 does not say who holds the lock. If the command line is killed in the middle of the exchange and a server starts at that moment, the plugin notices it only once the server's control address answers. Do not start RustHost before the call has ended.

To move to another computer, install RustHost and this plugin there. Run `status`, which creates `backups` in the data folder as a private folder, copy the archive into it, and restore. Install the plugins that `missing_plugins` names. RustHost checks the application, its approval and its publisher again when it starts.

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

Keep manual certificates and keys outside the site folder. The plugin refuses to back up or replace a site containing either file, even when you omit `tls`. To restore distinct certificate and key files, configure separate destination paths or restore the archived settings too. A data-only restore with `settings` requires the same site directory on both installations.

A site file with several names on disk (hard links) counts as a link, because RustHost does not serve it. `create` reports how many were left out, and refuses an application that has any.

**Archives are not encrypted.** They hold everything your users stored, and with `include` also private keys. Whoever has the onion identity can impersonate the onion service. Checksums detect damage, not a deliberate change, so restore only archives you trust.

### Format

An archive is a plain `.tar` with mode 0600. `backup.json` comes first and has `"format": 1`. Files follow in byte order of their names, laid out as in the data folder, and `SHA256SUMS` is last. Without the plugin, `tar xf` and `sha256sum -c SHA256SUMS` work.

Reading and writing use a 256 KiB buffer, so memory use does not grow with the size of a file. It does grow with the number of entries in a folder: a backup holds the names in the folder that it reads, and in those above it, to sort them. `list` holds the names in the backup folder.

File names are stored as they are. Windows cannot store some that other systems can, such as `12:30.html` or `aux.css`. There, `preview` and `restore` name such a file and refuse, and `verify` still works. A disk that ignores case cannot hold two names that differ only in case, which `restore` reports while it unpacks, before anything changes.

## Where archives go

By default in `backups` in the data folder, which stays when the plugin and its data are deleted. Keep a copy on another disk. To write there directly, choose an existing absolute folder outside the data folder.

```sh
mkdir -m 700 /Volumes/Backup/rusthost
rusthost-engine plugin settings rusthost-backup --set destination=/Volumes/Backup/rusthost --data-dir data
```

Every operation except `recover`, which uses no archives, checks the folder first and refuses it if

- it is, contains or is inside the site folder of `settings.toml`, or
- on macOS and Linux, its permissions let other accounts in. `chmod 700` corrects that. A disk without permissions, such as many USB drives, cannot be used directly. Copy archives there yourself.

A restore checks `backups` in the data folder as well, because replaced data goes there.

What this does not cover: RustHost serves only its site folder, but it does not reserve the name `backups`. It accepts `[site] directory = "backups"` and would then publish what is in there. The plugin refuses to work with such settings, but cannot stop RustHost from serving them. It also does not know about a settings file given with `--config`, a folder served with `--serve`, or another server on this computer. On Windows it does not check who can open the folder.

Copy or delete archives as ordinary files. The plugin never deletes one.

### Unfinished files

Each job reserves a unique `.rusthost-backup-ID.partial` file in the backup folder and publishes a `.tar` only when complete. A killed job can leave its partial file and, on disks without hard links, an empty `.NAME.tar.claim`. Other jobs leave these alone because another machine may still be writing. Remove leftovers only after confirming that all writers using the folder have stopped. `list` shows neither.

A killed job can also leave files in the plugin's state folder. The next `create` or `restore` removes its own, and `recover` removes all.

## Troubleshooting

| Message | What to do |
| --- | --- |
| `stop RustHost first` | Stop the server. The same command then works without it |
| `a restore was interrupted` | Stop RustHost and call `recover` |
| `the restore is not complete and the site stays closed` | RustHost was started too early. Stop it and call `recover` |
| `other accounts can open the backup folder` | Run the `chmod` in the message, or choose another folder |
| `the backup folder and the site folder overlap`, or `[site] directory = "backups"` cannot be used | Give the site its own folder. If RustHost has served the old one, treat the archives in it as public |
| `in the data folder overlap` | Two parts of the archive would go to the same place. Correct `[tls.manual_cert]` or leave out `tls` |
| `a file changed while it was read` | Try again when nobody edits the site |
| `uploads are missing or are being deleted` | Try again. If it stays, an upload is missing from the data folder |
| `do not match what the operator approved` | The application's files were changed. Back up its data alone with its ID as `target` |
| `belongs to another publisher` | Move the current `app-data/ID` folder away yourself if you are sure |
| `not enough free disk space` | A restore needs the size of the archive in the data folder. Windows reports a full disk only when it is reached |
| `cancelled` or timed out after 6 hours | Raise the limit with `plugin settings rusthost-backup --set limits.job_timeout="12 h"` |

## What RustHost still has to provide

The plugin works with today's engine and changes nothing in it. These points need engine work, each as its own decision.

1. **A snapshot and restore service.** The platform document plans one, but protocol 1 has none. So the plugin reads the data layout itself, and a restore needs a stopped server. With a service, RustHost could pause the application and exchange its data while running.
2. **A restore state in the application journal.** Until then, the plugin closes a site during the exchange with a deployment record that RustHost cannot read. That is documented to fail closed, but RustHost cannot say that a restore is the cause.
3. **Coordination.** The smallest useful step is that the greeting or the call says that the caller holds `runtime/instance.lock` for the whole call, and that RustHost keeps it until the plugin process has ended, also when the command line is killed. That closes the gap under [Keep RustHost stopped](#keep-rusthost-stopped).
4. **A reserved backup folder.** `backups` should be a reserved name like `runtime`, `plugins` and `app-data`, so RustHost refuses it as the site folder. The place of any other destination should be compared with the site when RustHost starts.
5. **The path of the settings file.** A plugin is not told about `--config`. With another path, the site folder and certificate from `settings.toml` in the data folder count.
6. **The engine version in the greeting.** Archives cannot record it, and the plugin cannot compare it.
7. **Plugin operations in the console and administration page.** They show this plugin's settings and jobs, but only the command line can start a backup.

## Development

```sh
cargo clippy --locked -p rusthost-backup --all-targets --all-features -- \
  -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked -p rusthost-backup
```

The tests drive the real program on synthetic data folders. A release also needs release targets and a reviewed `licenses/THIRD-PARTY.txt`.
