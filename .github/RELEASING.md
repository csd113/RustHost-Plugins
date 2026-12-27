# Official plugin releases

**Publication is disabled.** The checkout has no official key, signed catalogue or plugin release targets. The [release workflow](workflows/release.yml) implements [the approved signing process](https://github.com/csd113/RustHost/blob/4a75a9986646f03f6d1a6bff6891531e6662c7a3/docs/architecture/application-and-plugin-platform.md#106-official-signing-and-key-management). A developer can still build and install an unsigned local package with RustHost's explicit trust prompt.

## Before the first publication

Connor must confirm public distribution of the private engine work, licensing, the integration into `main` and each release independently. These instructions do not authorize changes. Keep every plugin's `release-targets` absent until that plugin and its platforms are approved.

### Repository protections

Keep Actions read-only by default and disable workflow approval of pull requests. Apply [active rulesets](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets) in separate layers. Verify the repository ID `1509511041`, owner `csd113` and user ID `1637164` against GitHub before configuration.

| Scope | Active rules | Bypass |
| --- | --- | --- |
| `refs/heads/main` | Require a PR, up-to-date branch and the exact `CI required` check from GitHub Actions (app 15368). Block deletion and force-push. | None |
| `refs/heads/main` | Restrict updates. Connor reviews the final diff, including workflow, build, verifier, notices, key, catalogue and release inputs, before merging. | Connor only, through a PR |
| `refs/tags/rusthost-*-v*` | Restrict creation. | Connor only, creation layer only |
| `refs/tags/rusthost-*-v*` | Restrict updates and deletions. | None |

Use an individual [ruleset actor](https://docs.github.com/en/rest/repos/rules#create-a-repository-ruleset) of type `User`, ID 1637164, mode `pull_request` on the update layer and `always` only on the tag creation layer. An admin role, write role or app would grant broader access. GitHub [prevents authors from approving their own PRs](https://docs.github.com/en/pull-requests/how-tos/review-pull-requests/approving-a-pull-request-with-required-reviews). For owner-authored PRs, record the owner's review of the exact head and require the owner alone to merge. If a formal approving review by Connor is required, a different authorized person must open the PR. Do not bypass checks to resolve this.

In **Settings → Environments**, create both [protected environments](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments). Set required reviewers to Connor alone, leave **Prevent self-review** off, disable **Allow administrators to bypass configured protection rules** and select **Selected branches and tags**. Add one branch rule `main` and one tag rule `rusthost-*-v*`. The tag rulesets above supply protection. A name filter alone cannot protect a tag.

| Environment | Jobs | Environment secrets |
| --- | --- | --- |
| `release-signing` | `sign`, then later `catalogue` | `MINISIGN_KEY`, `MINISIGN_PASSWORD` |
| `release` | `publish` only | None |

On GitHub Free, Pro and Team, required reviewers are available for public repositories. Recheck the plan and all rules after visibility or ownership changes. If any protection or individual actor is unavailable, stop before activation.

Also review [GitHub release immutability](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) with Connor before the first release. Enabling it protects published asset bytes as well as tags for subsequent releases. Check the actual [repository setting](https://docs.github.com/en/rest/repos/repos#check-if-immutable-releases-are-enabled-for-a-repository) with admin read access. Keep the independent protections, draft checks and verified readbacks.

### Verify enforcement before storing secrets

Read back `repos/csd113/RustHost-Plugins/rulesets` and each ruleset by ID with an account able to see bypass lists. Check enforcement, selectors, owner-only exceptions and the check's app ID. Read both environments, their deployment branch policies and secret **names**. Verify reviewer ID, self-review and bypass in Settings. Confirm repository and organization secrets do not supply signing credentials. Keep `APPROVED_RELEASE_SHA` unset.

With separate authorization, exercise the rules without production credentials. Confirm non-owner tag creation, retagging, deletion, direct pushes, a missing required check and a development deployment are denied. Verify three separate waits and approvals for the two environments in sequence on a permitted ref. Inspect [review history](https://docs.github.com/en/rest/actions/workflow-runs#get-the-review-history-for-a-workflow-run) after each wait. The expected records are one `release-signing`, then also one `release`, then a second `release-signing`. The API identifies the reviewer and environments but gives no attempt or job binding. The workflow checks exact cumulative counts on attempt 1 without assuming response order. A combined, reused, missing or ambiguous approval blocks release. If GitHub cannot enforce three independent waits, suspend activation for a separate design review. Local fixtures cannot prove account enforcement.

### Offline key and engine trust

1. Connor creates an encrypted Ed25519 key with [Minisign 2](https://jedisct1.github.io/minisign/) on a trusted offline computer. Run `minisign -G -E -s publisher.key -p publisher.pub` and enter a strong unique password at the prompt. The `-E` flag selects Ed25519. The default SLH-DSA key in Minisign 2 is incompatible with the RustHost package format. Store two encrypted backups on separate offline media at different locations. Store the password separately.
2. Restore a backup into private offline storage. Sign a harmless file with `minisign -S -s restored.key -m check.txt`. Verify with `minisign -V -H -p publisher.pub -m check.txt -x check.txt.minisig`, compare the full public key independently and record the test date and result. Repeat after rotation. GitHub cannot serve as a backup.
3. After approval, copy only the exact public file to `catalogue/official.pub`. Set the repository variable `OFFICIAL_KEY_SHA256` to the lowercase first field of `shasum -a 256 catalogue/official.pub`, including the file's actual line endings. Compare against the offline copy and the Git blob. Coordinate pin and key PR together so CI can verify the candidate. Avoid concurrent merges during setup.
4. Arrange a separately reviewed engine change to trust the complete public key as active in `OFFICIAL_KEYS` for `csd113/RustHost-Plugins`. Verify the intended engine build, official source and operator confirmation path. Never use a disposable key as official trust.
5. Only after the protections pass, Connor enters the complete encrypted file and password through the trusted `release-signing` environment UI. Never put these in chat, command arguments, repository secrets, log output or workflow artifacts. The two signing jobs use read-only contents and Actions access. Only the publication job receives contents write and it has no signing credentials.

### One release at a time

Review `plugin.toml`, Cargo version, notes in the plugin's `catalogue.toml`, checked platforms, notices and actual package tests. Add only approved `package.metadata.ci.release-targets` from the [native map](scripts/targets.json). Confirm the exact integrated main commit has passed its own push workflow, including **CI required**. A manual result cannot authorize publication.

For one approved plugin, version, target list and tag, set the repository variable `APPROVED_RELEASE_SHA` to that exact 40-character main SHA. Connor creates only that protected tag at that SHA. Hold main steady, review every deployment and clear the variable after publication or immediately on suspension. Cancel any queued or running releases on suspension. A queued run can retain its original variable values. Each catalogue PR changes main. Recheck CI and obtain a new SHA and authorization for the next plugin.

## What the workflow does

`prepare → native → build → check → sign → verify → publish → catalogue`

- A manual dispatch on a branch builds and checks unsigned packages for a plugin with declared targets. A push or manual dispatch on an existing protected `<package>-v<version>` tag can proceed further only for the owner in the official repository. Cargo, the plugin manifest and the tag must agree. The workflow never creates the tag.
- To retry before publication, check for a leftover draft first. Start a fresh dispatch on the same approved tag. [Reruns retain the run ID](https://docs.github.com/en/actions/reference/workflows-and-actions/variables) and the approval history does not identify the attempt, so official tag runs refuse a second attempt. Unsigned branch checks can be rerun.
- An unprivileged job builds `rusthost-pack` at RustHost revision `4a75a9986646f03f6d1a6bff6891531e6662c7a3` and the [verifier](release-check). Separate native jobs validate one plugin without caches and build the release executable. Each records its hash and compiled dependency IDs. Cargo's local build logs stay on the runner.
- A clean runner packages each verified binary with `plugin.toml`, referenced schemas, `README.md`, `LICENSE` and `licenses/THIRD-PARTY.txt`. Extra helpers and resources require a reviewed file list before release. The installer's reader verifies the archive, executable platform, schemas and file digests. The checks compare the unpacked contents against the approved inputs and scan for build paths. Remapping and scanning are best effort. Review the native artifacts for platform-specific debug information before approval.
- Only the package and catalogue signing jobs receive the signing environment. Both check [recorded approvals](https://docs.github.com/en/rest/actions/workflow-runs#get-the-review-history-for-a-workflow-run) and tool hashes. Neither builds nor runs plugin code. The packer reads the key from a private temporary file. The signing step removes it on success and failure.
- Before the first signing approval review the unsigned receipt, source SHA, run and attempt, targets, tool digests, dependencies, release notes and package contents. A prehashed Ed25519 minisign signature covers the exact `package.sums` bytes. The read-only `verify` job checks the full publisher key and unchanged package digest and binary. Review the final archive SHA-256 and size for each `<id>-<version>-<target>.rhp` before approving the `release` environment.
- Only `publish` has write permission. It refuses existing drafts and releases, uploads a draft for the exact tag, reads each asset back by ID, checks the bytes and rechecks the draft before publishing. Before GitHub requests the next approval, this job downloads and verifies all new and retained assets. Review the release IDs, asset IDs, sizes and hashes in its summary. The final job must reproduce this receipt. GitHub's latest release does not select plugins.
- Review the published assets before the separate catalogue approval. That job downloads the new release and every retained release again by tag and asset ID. Sizes, hashes, signatures, release notes and manifest metadata must match. The pinned packer builds format 1 using publisher `RustHost`, homepage `https://github.com/csd113/RustHost-Plugins` and `https://github.com/csd113/RustHost-Plugins/releases/download/<id>-v<version>/<file>`. Notes include the tag, source SHA and run attempt. The first catalogue uses serial 1. Each publication adds one plugin version, preserves earlier entries and advances the serial by one.
- Connor reviews and commits the two delivered files as `catalogue/catalogue.json` and `catalogue/catalogue.json.minisig` on `main` before the next release. CI verifies both bytes and serial continuity. No job pushes a catalogue or accepts a successor key for operators.

After the catalogue merge, compare both default-branch files byte for byte with the approved artifact. Verify the detached signature against the pinned full key and confirm committed-catalogue CI. In a clean trusted engine use `source list`, `plugin check-updates --source official`, `plugin available`, then install and verify the named plugin. Check that a further refresh discovers updates without installing anything. Review Arti's recommended path only when Tor hosting is authorized.

## Failure, rotation and compromise

On mismatch, stop and preserve the last valid catalogue and receipts. Clear authorization and cancel active runs. Keep a failed draft private for review. Never resume a partial upload blindly. After publication, a failed readback or catalogue job may leave a release outside the catalogue. Compare the exact release ID, tag, asset IDs, bytes, publisher and workflow evidence. If trustworthy, obtain a separate recovery review to finish only the missing catalogue handoff with fresh approvals. Never overwrite published assets, move a protected tag, force a rerun or skip checks.

For planned rotation, generate, back up and restore-test a successor offline. Ship a separately approved engine trusting both keys before switching signing. For every offered package compare against trusted records, re-sign unchanged `package.sums`, verify its unchanged package digest and record new archive hashes and sizes. Prepare the new public pin and a freshly signed catalogue. Each operator must see and confirm both full keys for each source, including applicable file installs. Declining keeps the current key in use until revoked. Retire the old key only after the transition in a later engine. Older engines need an update.

The ordinary workflow deliberately refuses key swaps and release replacement. Rotation requires separate approval of the old and new pins, preserved receipts, an immutable destination for re-signed files, the exact new catalogue and a coordinated one-time continuity review. Resolve the new asset locations and any contract changes with the engine owner first. Do not silently replace an existing filename or relax the normal checks.

For suspected compromise, stop releases immediately and remove signing access and both signing secrets. Preserve evidence, withdraw the affected catalogue and any assets that cannot be matched to trusted builds. Reconcile the rest against independent records. Coordinate core revocation and successor trust, publish a security notice covering dates, affected digests and operator actions, then re-sign only reconciled content under a separately reviewed recovery plan. An accepted successor never restores a revoked key. Operators can revoke a key locally and decide whether to disable installed plugins. RustHost makes no background revocation checks. Operators learn through notices or an engine update.

## Maintaining third-party notices

Each implemented plugin must provide a notice index at `licenses/THIRD-PARTY.txt` covering the union of normal and build dependencies on the checked targets. It includes per-crate versions, registry checksums or exact Git revisions, declared licenses and references to the corresponding texts. Use the locked packages and their upstream notices. Include required native-library attributions and source availability. Review applicable license choices when alternatives exist.

Compare `cargo tree --locked -p <plugin> --edges normal,build --target <triple>` with the inventory on dependency changes. A text identifier is the first twelve lowercase hex digits of SHA-256 over its UTF-8 text with LF endings, excluding trailing whitespace. Release checks reject a compiled dependency without a matching notice or a missing or altered text. The check cannot determine legal sufficiency.
