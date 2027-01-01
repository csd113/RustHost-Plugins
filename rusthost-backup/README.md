# RustHost Backup & Restore

Creates, lists, inspects, verifies and restores backups of the site in one RustHost data folder: a static website, or an installed `.rha` application with its SQLite database, uploads and settings.

This is the `rusthost-backup` 0.1.0 plugin for [issue 2](https://github.com/csd113/RustHost-Plugins/issues/2). It uses the [operator Backup extension in SDK 58875c4f](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/crates/rusthost-plugin/README.md#operator-backup) to plugin protocol 1. It requires a matching engine with coordinated Backup calls. A package probe can succeed without this context, but every operation refuses to run without it. Engine integration was tested on macOS ARM64. CI targets Linux and macOS on ARM64 and x86-64, plus Windows x86-64. There is no release.

Use [Backup & Restore in the web admin panel](#web-admin-panel) or the [command line](#command-line). To keep the same `.onion` address, [include Arti's Tor keys](#back-up-and-restore-arti-tor-keys) when creating **and** restoring the backup.

Only an operator can call the plugin. Applications, visitors and other plugins cannot. It makes no network connections, sends no telemetry and never runs on its own.

## Install

Sign in to the RustHost web admin panel, open **Plugins → Install from a file**, select the trusted Backup `.rhp` package and review its permissions. Enable Backup before using it.

This command-line example builds, packages and installs Backup using the data folder `data`.

```sh
cargo build --release --locked --manifest-path rusthost-backup/Cargo.toml
rusthost-pack plugin --manifest rusthost-backup/plugin.toml \
  --binary target/release/rusthost-backup --target aarch64-apple-darwin --out ./dist
rusthost-engine plugin install ./dist/rusthost-backup-0.1.0-aarch64-apple-darwin.rhp \
  --trust-unverified --data-dir data
```

## Use

### Web admin panel

Open **Backup & Restore → Open backups**. Check the site and destination before continuing. The default destination is `rusthost-data/backups/`.

1. Choose **Create backup**. Select **Current site and its data** or one application's data. Under **Also include**, select any sensitive items you need, then choose **Create backup**.
2. Under **Available archives**, choose **Verify** to check the contents and digests. **Inspect** only reads the archive description.
3. To restore a trusted archive, choose **Restore…** beside it. Select any settings or identities to replace under **Also include**, then choose **Verify and preview**.
4. Review the files RustHost will replace, the selected extras and any missing plugins. Re-enter your administrator password to approve the restore. Check both **File exchange complete** and the hosting status afterward.

RustHost pauses all hosting, including Tor, for restores, recovery and backups that include the onion identity. The admin panel stays open. RustHost checks recovery before restarting hosting. For details, see the [engine’s web admin guide](https://github.com/csd113/RustHost/blob/rusthost-engine-alpha-1/docs/operations.md#backup--restore-in-web-administration).

### Back up and restore Arti Tor keys

**Archives are unencrypted.** Anyone with the private key can impersonate your onion service. Keep archives and replaced data private and outside every served folder.

The **Tor onion identity** checkbox starts unchecked in both dialogs. By default, backups omit the key and restores leave the current identity in place. Selecting this option restores the identity **along with the site or application data**.

1. In **Create backup**, select **Also include → Tor onion identity**. This includes [Arti's private key, Tor state and address record](../rusthost-arti/README.md#the-onion-identity), excluding the cache.
2. Once the backup finishes, choose **Verify** and check that **Sensitive extras** lists **Tor onion identity**.
3. Before restoring, make sure Arti is installed on the destination. If moving hosts, take the old onion service offline first. Never run two copies of the same identity at once.
4. Choose **Restore… → Also include → Tor onion identity**. Select **Verify and preview** and check that **Restore extras** lists **Tor onion identity** before approving.
5. Once Arti is running, check that its `.onion` address matches the original.

### Command line

Enable the installed plugin before calling it. Jobs show progress. Stop one with Ctrl-C or `rusthost-engine job cancel NUMBER`. For CLI operations, stop RustHost yourself before creating a backup with Tor keys, restoring or running recovery.

```sh
rusthost-engine plugin call rusthost-backup.status --data-dir data
rusthost-engine plugin call rusthost-backup.create --data-dir data
rusthost-engine plugin call rusthost-backup.list --data-dir data
rusthost-engine plugin call rusthost-backup.verify --args '{"archive":"NAME.tar"}' --data-dir data
```

| Operation | Arguments | RustHost may run during the CLI call |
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

#### Restore

1. Run `preview`. It lists the current data that would be replaced, the publisher and plugins of the application, and a `confirmation` code.
2. Stop RustHost.
3. Run `restore` with the code. It is needed only if something would be replaced, and is valid only for this archive, these options and this current application.

```sh
rusthost-engine plugin call rusthost-backup.preview --args '{"archive":"NAME.tar"}' --data-dir data
rusthost-engine plugin call rusthost-backup.restore \
  --args '{"archive":"NAME.tar","confirm":"CODE"}' --data-dir data
```

#### Include Tor keys from the command line

With RustHost stopped, pass `onion-identity` to `create`. For a later restore, use the same option in both `preview` and `restore`. Replace `NAME.tar` with the archive name and `CODE` with the confirmation from that preview.

```sh
rusthost-engine plugin call rusthost-backup.create \
  --args '{"include":["onion-identity"]}' --data-dir data
```

Before restoring, check that Arti is installed on the destination and the old onion service is offline. Review the preview before running the restore command.

```sh
rusthost-engine plugin call rusthost-backup.preview \
  --args '{"archive":"NAME.tar","include":["onion-identity"]}' --data-dir data
rusthost-engine plugin call rusthost-backup.restore \
  --args '{"archive":"NAME.tar","include":["onion-identity"],"confirm":"CODE"}' --data-dir data
```

### Restore and recovery

The plugin first checks that every part has a place of its own inside the data folder. Restore and recovery refuse links anywhere in the exchange paths. The plugin unpacks and checks everything next to the live data. It synchronizes the staged files and, on Unix, their directories before exchanging the folders. An error, cancellation or full disk up to that point leaves the live data unchanged.

The plugin writes its recovery journal before marking the deployment as restoring. Publishing the final deployment commits the exchange. If an earlier step fails, the plugin tries to put the old data back. If a journal remains or the result is uncertain, choose **Run recovery** in the panel or keep RustHost stopped and run `recover` from the CLI. Recovery rechecks the exchange paths and reports `rolled-back`, `completed`, or `nothing-to-do`. A cleanup or durability error after publication does not mean the old data was restored. Only RustHost can confirm application activation after restart.

Replaced data is never deleted. The answer names its folder, `backups/replaced-TIME` in the data folder, which is laid out like the data folder. The record of the application from before is in it as `runtime/app/deployment.toml`, written before the restored data counts. Delete the folder yourself when you no longer need it. Data of other applications is not touched.

#### Coordination

RustHost supplies the resolved data folder, site root, settings path and server state for each operator call. During `create` it pauses changes to the selected running application through the reply. The SDK holds `runtime/backup.lock` for the worker session, and the plugin locks its own staging area separately.

Backup reads the selected settings file and stores it as `settings.toml` in the archive. Exchange paths must stay inside the data folder. If the settings file is external, omit `settings` on restore. For a custom configuration, use the same configuration for preview, restore and recovery.

To move to another computer, install RustHost and enable Backup there. Choose **Open backups** or run `status` to check the destination. Copy the trusted archive there privately and choose **Refresh** in the panel. Install Arti before restoring an onion identity and check the preview for other required plugins. RustHost checks the application, its approval and its publisher again when it starts.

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

By default in `backups` in the data folder, which stays when the plugin and its data are deleted. Keep a copy on another disk. To write there directly, choose an existing absolute folder outside the data folder. Set `BACKUP_DIR` to your chosen path before running these commands.

```sh
mkdir -m 700 "$BACKUP_DIR"
rusthost-engine plugin settings rusthost-backup --set "destination=$BACKUP_DIR" --data-dir data
```

Every operation except `recover`, which uses no archives, checks the folder first and refuses it if

- it overlaps the selected site root (including private application code) or the site directory in the selected configuration, or
- on macOS and Linux, its permissions let other accounts in. `chmod 700` corrects that. A disk without permissions, such as many USB drives, cannot be used directly. Copy archives there yourself.

A restore checks `backups` in the data folder as well, because replaced data goes there.

The plugin cannot prevent a different server or a future configuration from serving the archive folder. On Windows it does not check who can open the folder.

Copy or delete archives as ordinary files. The plugin never deletes one.

### Unfinished files

Each job reserves a unique `.rusthost-backup-ID.partial` file in the backup folder and publishes a `.tar` only when complete. A killed job can leave its partial file and, on disks without hard links, an empty `.NAME.tar.claim`. Other jobs leave these alone because another machine may still be writing. Remove leftovers only after confirming that all writers using the folder have stopped. `list` shows neither.

A killed job can also leave files in the plugin's state folder. The next `create` or `restore` removes its own, and `recover` removes all.

## Troubleshooting

| Message | What to do |
| --- | --- |
| `stop RustHost first` | Stop the server. The same command then works without it |
| `a restore was interrupted` | Choose **Run recovery** or stop RustHost and call `recover` from the CLI |
| `other accounts can open the backup folder` | Run the `chmod` in the message, or choose another folder |
| `the backup folder and the site folder overlap`, or `[site] directory = "backups"` cannot be used | Give the site its own folder. If RustHost has served the old one, treat the archives in it as public |
| `in the data folder overlap` | Two parts of the archive would go to the same place. Correct `[tls.manual_cert]` or leave out `tls` |
| `a file changed while it was read` | Try again when nobody edits the site |
| `uploads are missing or are being deleted` | Try again. If it stays, an upload is missing from the data folder |
| `do not match what the operator approved` | The application's files were changed. Back up its data alone with its ID as `target` |
| `belongs to another publisher` | Move the current `app-data/ID` folder away yourself if you are sure |
| `not enough free disk space` | A restore needs the size of the archive in the data folder. Windows reports a full disk only when it is reached |
| `cancelled` or timed out after 6 hours | Raise the limit with `plugin settings rusthost-backup --set limits.job_timeout="12 h"` |

## Development

```sh
cargo clippy --locked --manifest-path rusthost-backup/Cargo.toml --all-targets --all-features -- \
  -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked --manifest-path rusthost-backup/Cargo.toml
```

The tests drive the real program on synthetic data folders. The locked third-party dependency notices are in [licenses/THIRD-PARTY.txt](licenses/THIRD-PARTY.txt). The release workflow declares the five standard native targets; only macOS ARM64 runtime acceptance has been verified.
