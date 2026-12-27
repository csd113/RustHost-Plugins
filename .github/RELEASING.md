# Official plugin releases

Development pushes and PRs need no release approval. Normal CI checks affected plugins and the release tooling. An unsigned branch dispatch stops after package verification. Only a protected plugin tag on the current green `main` can request production signing.

## Release one plugin

After the one-time setup below, use Connor's configured Git identity and existing GitHub CLI login from the repository root. Check the selected plugin's Cargo and manifest versions, release notes in `catalogue.toml`, notices and `package.metadata.ci.release-targets`. Review distribution rights for the intended platforms. Start with Arti, then Image, then Transcode, each at 0.1.0. Use the current full main SHA for each operation.

```sh
node .github/scripts/release/official.mjs rusthost-arti-v0.1.0 <full-main-sha>
```

1. The [local command](scripts/release/official.mjs) checks the owner, current main, push CI, local inputs and trusted catalogue baseline. It creates the exact tag or follows its existing first-attempt run. Keep the command running. The [workflow](workflows/release.yml) validates the selected plugin on its declared [native runners](scripts/targets.json), builds locked binaries, checks dependency notices and scans for private build paths. The pinned RustHost packer builds each archive. A clean job checks its contents, platform, manifest, protocol, schemas and file digests with the installer reader.
2. **Review once** in the linked run. Check the exact tag, version, full SHA, targets, notes and unsigned receipt. Approve the single `release-signing` deployment only for that candidate. The release job checks the recorded owner review, tag, main and its CI. Reruns cannot inherit approval. There is no per-release repository variable.
3. This job signs the packages, verifies signatures and unchanged content, uploads a draft and compares each downloaded asset with the verified bytes before publication. It checks the published IDs and downloads the new and retained packages by ID. It verifies SHA-256, size, publisher, compatibility and notes, then signs and verifies the next catalogue. One new plugin version advances the serial by one. Existing versions and other plugins must survive unchanged.
4. The command verifies the signed result against the main key, baseline, run, version and targets. It commits only `catalogue/catalogue.json` and `catalogue/catalogue.json.minisig` on `catalogue/<exact-plugin-tag>` using a temporary index. It opens a normal PR, waits for `CI required` and merges only a clean, unchanged PR. A blocked PR stays open. No override is requested.
5. The command compares both served files byte for byte at [RustHost's official URL](https://raw.githubusercontent.com/csd113/RustHost-Plugins/HEAD/catalogue/catalogue.json) and [detached signature](https://raw.githubusercontent.com/csd113/RustHost-Plugins/HEAD/catalogue/catalogue.json.minisig). Wait for the new main commit's CI before releasing another plugin. Actions serializes publications and refuses another draft while a plugin release is missing from the signed baseline.

Verify availability on a trusted engine with `rusthost-engine plugin check-updates --source official` and `rusthost-engine plugin available`. Updates and installs require operator action.

## One-time setup

Keep the main PR, current CI, owner-only update and protected tag rules, immutable releases and default read-only Actions settings. If protection blocks a merge, stop and report it. Never use an administrative override. Keep `release-signing` restricted to the owner reviewer and selected main and plugin tag refs with administrative bypass disabled. The separate `release` environment is unused. The single deployment has Actions read and contents write for release publication. Only the two signing steps receive signing secrets. They receive no GitHub token. Native builds and packaging run before the deployment without write access. The owner command handles Git and PR operations locally.

### Offline key and engine trust

1. Connor creates an encrypted Ed25519 key with [Minisign 2](https://jedisct1.github.io/minisign/) on a trusted offline computer. Run `minisign -G -E -s publisher.key -p publisher.pub` and enter a strong unique password at the prompt. The `-E` flag selects Ed25519. The default SLH-DSA key in Minisign 2 is incompatible with the RustHost package format. Store two encrypted backups on separate offline media at different locations. Store the password separately.
2. Restore a backup into private offline storage. Sign a harmless file with `minisign -S -s restored.key -m check.txt`. Verify with `minisign -V -H -p publisher.pub -m check.txt -x check.txt.minisig`, compare the full public key independently and record the test date and result. Repeat after rotation. GitHub cannot serve as a backup.
3. After approval, copy only the exact public file to `catalogue/official.pub`. Set the repository variable `OFFICIAL_KEY_SHA256` to the lowercase first field of `shasum -a 256 catalogue/official.pub`, including the file's actual line endings. Compare against the offline copy and the Git blob. Coordinate pin and key PR together so CI can verify the candidate. Avoid concurrent merges during setup.
4. Arrange a separately reviewed engine change to trust the complete public key as active in `OFFICIAL_KEYS` for `csd113/RustHost-Plugins`. Verify the intended engine build, official source and operator confirmation path. Never use a disposable key as official trust.
5. With explicit owner authorization, Connor enters the encrypted key and password as `MINISIGN_KEY` and `MINISIGN_PASSWORD` in the protected `release-signing` environment. Keep them out of chat, logs, command arguments, repository secrets and artifacts. The workflow removes the private temporary key after each signing step.

## Failure, rotation and compromise

Keep the last verified catalogue and inspect the failing step. Before publication, resolve any private draft before a fresh dispatch on the unchanged tag. After publication, never replace assets or move a tag. If the local command stopped before opening a PR, use the same tag and SHA to retrieve the successful run's signed pair while available. If a PR already exists, preserve it and resolve the reported blocker through the normal PR process. If signing or readback failed after publication, reconcile the release against its receipts before any separately approved recovery.

For planned rotation, generate, back up and restore-test a successor offline. Ship a separately approved engine trusting both keys before switching signing. For every offered package compare against trusted records, re-sign unchanged `package.sums`, verify its unchanged package digest and record new archive hashes and sizes. Prepare the new public pin and a freshly signed catalogue. Each operator must see and confirm both full keys for each source, including applicable file installs. Declining keeps the current key in use until revoked. Retire the old key only after the transition in a later engine. Older engines need an update.

The ordinary workflow deliberately refuses key swaps and release replacement. Rotation requires separate approval of the old and new pins, preserved receipts, an immutable destination for re-signed files, the exact new catalogue and a coordinated one-time continuity review. Resolve the new asset locations and any contract changes with the engine owner first. Do not silently replace an existing filename or relax the normal checks.

For suspected compromise, stop releases immediately and remove signing access and both signing secrets. Preserve evidence, withdraw the affected catalogue and any assets that cannot be matched to trusted builds. Reconcile the rest against independent records. Coordinate core revocation and successor trust, publish a security notice covering dates, affected digests and operator actions, then re-sign only reconciled content under a separately reviewed recovery plan. An accepted successor never restores a revoked key. Operators can revoke a key locally and decide whether to disable installed plugins. RustHost makes no background revocation checks. Operators learn through notices or an engine update.

## Maintaining third-party notices

Each implemented plugin must provide a notice index at `licenses/THIRD-PARTY.txt` covering the union of normal and build dependencies on the checked targets. It includes per-crate versions, registry checksums or exact Git revisions, declared licenses and references to the corresponding texts. Use the locked packages and their upstream notices. Include required native-library attributions and source availability. Review applicable license choices when alternatives exist.

Compare `cargo tree --locked -p <plugin> --edges normal,build --target <triple>` with the inventory on dependency changes. A text identifier is the first twelve lowercase hex digits of SHA-256 over its UTF-8 text with LF endings, excluding trailing whitespace. Release checks reject a compiled dependency without a matching notice or a missing or altered text. The check cannot determine legal sufficiency.
