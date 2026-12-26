#!/usr/bin/env bash
# Run only on a new, unprivileged Linux build runner. Nothing is installed
# into the user's Cargo bin directory or retrieved in a signing job.
set -euo pipefail
: "${RUNNER_TEMP:?}"
: "${RELEASE_TOOLS:?}"
umask 077
mkdir "$RELEASE_TOOLS"
revision=07abd93f9533331f98aa6acf277aab507c92bbe9
repository=https://github.com/csd113/RustHost
# A local reader and an installed CLI do not share a Cargo resolution.
# Refuse to mix revisions even if each would build on its own.
cargo metadata --locked --no-deps --format-version 1 |
  jq -e --arg source "git+$repository?rev=$revision" '
    [.packages[] | select(.name == "release-check") | .dependencies[]
     | select(.name == "rusthost-package" and .kind == null) | .source] == [$source]
  ' >/dev/null
cargo build --release --locked -p release-check
target/release/release-check toml <Cargo.lock |
  jq -e --arg source "git+$repository?rev=$revision#$revision" '
    any(.package[]; .name == "rusthost-package" and .source == $source)
  ' >/dev/null
CARGO_PROFILE_RELEASE_TRIM_PATHS=object cargo install --locked \
  --git "$repository" --rev "$revision" \
  --root "$RUNNER_TEMP/packer" --target-dir "$PWD/target" \
  --features pack --bin rusthost-pack rusthost-package
install -m 700 target/release/release-check "$RUNNER_TEMP/packer/bin/rusthost-pack" "$RELEASE_TOOLS/"
