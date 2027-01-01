#!/usr/bin/env bash
# Check the private release verifier and each independent plugin in turn.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
for manifest in Cargo.toml rusthost-*/Cargo.toml; do
  echo "Checking $manifest"
  cargo fmt --manifest-path "$manifest" --all --check
  cargo check --manifest-path "$manifest" --locked --workspace --all-targets
  cargo clippy --manifest-path "$manifest" --locked --workspace --all-targets --all-features -- \
    -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
  cargo test --manifest-path "$manifest" --locked --workspace --all-features
done
