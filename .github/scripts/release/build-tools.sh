#!/usr/bin/env bash
# Run only on a new, unprivileged Linux build runner. Nothing is installed
# into the user's Cargo bin directory or retrieved in the publishing job.
set -euo pipefail
: "${RUNNER_TEMP:?}"
: "${RELEASE_TOOLS:?}"
umask 077
mkdir "$RELEASE_TOOLS"
revision=58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c
repository=https://github.com/csd113/RustHost
# A local reader and an installed CLI do not share a Cargo resolution.
# Refuse to mix revisions even if each would build on its own.
for manifest in Cargo.toml rusthost-*/Cargo.toml; do
  cargo metadata --manifest-path "$manifest" --locked --no-deps --format-version 1
done | jq -se --arg source "git+$repository?rev=$revision" '
    [.[].packages[].dependencies[] | select(.name == "rusthost-package" or .name == "rusthost-plugin")] as $deps |
    ([$deps[].name] | unique) == ["rusthost-package", "rusthost-plugin"] and
    all($deps[]; .source == $source) and
    any(.[].packages[]; .name == "release-check" and
      any(.dependencies[]; .name == "rusthost-package" and .kind == null))
  ' >/dev/null
cargo build --release --locked -p release-check
for lock in Cargo.lock rusthost-*/Cargo.lock; do
  target/release/release-check toml <"$lock"
done | jq -se --arg source "git+$repository?rev=$revision#$revision" '
    [.[].package[] | select(.name == "rusthost-package" or .name == "rusthost-plugin")] as $deps |
    ([$deps[].name] | unique) == ["rusthost-package", "rusthost-plugin"] and
    all($deps[]; .source == $source)
  ' >/dev/null
# Cargo installs a Git checkout as a path crate. Include its revision in
# the build fingerprint even on a local rehearsal reusing target/. Leave
# path remapping to Cargo's release profile.
revision_flag="--cfg=rusthost_packer_revision=\"$revision\""
if [[ -n ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
  export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$'\x1f'}$revision_flag"
else
  export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$revision_flag"
fi
CARGO_PROFILE_RELEASE_TRIM_PATHS=object cargo install --locked \
  --git "$repository" --rev "$revision" \
  --root "$RUNNER_TEMP/packer" --target-dir "$PWD/target" \
  --features pack --bin rusthost-pack rusthost-package
install -m 700 target/release/release-check "$RUNNER_TEMP/packer/bin/rusthost-pack" "$RELEASE_TOOLS/"
