#!/usr/bin/env bash
# rustup reads rust-toolchain.toml in the checkout. Also check the programs
# on PATH, including on Windows where the tool output can use CRLF.
set -euo pipefail
target=${1:?expected native target}
version=$(tr -d '\r' <rust-toolchain.toml | sed -n 's/^channel = "\([0-9.]*\)"$/\1/p')
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
rustup toolchain install --profile minimal --no-self-update
for tool in rustc cargo; do
  info=$("$tool" -vV | tr -d '\r')
  printf '%s\n' "$info"
  if [[ $(sed -n 's/^release: //p' <<<"$info") != "$version" ||
        $(sed -n 's/^host: //p' <<<"$info") != "$target" ]]; then
    echo "::error::Expected $tool $version for $target"
    exit 1
  fi
done
