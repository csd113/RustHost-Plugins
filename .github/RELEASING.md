# Official plugin releases

## Release one plugin

1. Review the plugin’s Cargo and manifest versions, `catalogue.toml` notes, distribution rights, notices and `package.metadata.ci.release-targets`. Once the owner authorizes publication, push the protected tag `<plugin-id>-v<version>` at the exact current `main` commit after its ordinary push CI passes. For example, Arti 0.1.2 uses `rusthost-arti-v0.1.2`. Release Arti, Image and Transcode independently.
2. Review the [release run](workflows/release.yml) once. Check the tag, commit, target list, notes and package hashes. Approve the existing `release-signing` deployment only for that candidate. The name identifies the protected environment. No project key, password, repository variable, local release script or catalogue PR is needed.

A branch dispatch rehearses packaging without publishing. Pull requests and ordinary CI never request release approval.

## Repository settings

Enable [immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) before the first publication. GitHub applies immutability at publication. Keep the main PR and CI requirements, owner-only protected tags, default read-only workflow permissions and the environment’s required owner review and ref restrictions. Keep administrative bypass disabled. Only the publication job uses the temporary GitHub job token for release writes and approval, CI and attestation reads.

## What the workflow verifies

The native runners test and build the selected plugin. The pinned RustHost packer creates each `.rhp` once. A clean job checks the exact bytes, installer compatibility, manifest, schemas, executable, notices, file hashes and private build paths. The publishing job rechecks the owner’s approval, protected tag, current main commit, push CI and package receipts.

Each stable release carries a complete format-1 `catalogue.json`. The workflow verifies the preceding catalogue against GitHub’s release attestation and the existing assets, retains previous entries, adds the selected version and increments the serial once. The first stable release starts at 1. Prereleases leave the stable catalogue unchanged.

The workflow checks the draft asset set, IDs, sizes, GitHub SHA-256 digests and downloaded bytes before publishing. It then verifies the immutable release by tag, downloads every new asset again and runs [gh release verify-asset](https://cli.github.com/manual/gh_release_verify-asset) against GitHub’s signed release attestation. Stable publication must also make this release the latest. The catalogue and packages become visible together.

## Installation and recovery

Run `rusthost-engine plugin check-updates --source official`, then `rusthost-engine plugin available`. [Review and install](../README.md#installing-and-updating-one-plugin) only the intended plugin. The engine checks the public GitHub API for the pinned repository and Actions publisher, immutable release, exact asset, size and SHA-256. It does not require GitHub CLI, credentials or a local signing key. Checksums alone cannot authenticate a local copy.

A failed draft check stops publication. Investigate the draft and receipts before an authorized fresh dispatch on the same tag. Rerunning an attempt cannot reuse its approval. If a post-publication check fails, the release may already be public. Stop further releases, inspect the GitHub attestation and compare the release and asset IDs and hashes with the run. Never move the tag or replace published assets. A suspected compromise requires an owner-led review and notice to operators. RustHost makes no background checks.

## Maintaining third-party notices

Each implemented plugin must provide a notice index at `licenses/THIRD-PARTY.txt` covering the union of normal and build dependencies on the checked targets. It includes per-crate versions, registry checksums or exact Git revisions, declared licenses and references to the corresponding texts. Use the plugin’s own Cargo.lock and the locked packages and their upstream notices. Include required native-library attributions and source availability. Review applicable license choices when alternatives exist.

Compare `cargo tree --locked --manifest-path <plugin>/Cargo.toml --edges normal,build --target <triple>` with the inventory on dependency changes. A text identifier is the first twelve lowercase hex digits of SHA-256 over its UTF-8 text with LF endings, excluding trailing whitespace. Release checks reject a compiled dependency without a matching notice or a missing or altered text. The check cannot determine legal sufficiency.
