#!/usr/bin/env bash
# Checks that a plugin can be released and prints package, version and build
# matrix as GitHub Actions outputs. On a tag, the plugin and version come from
# the tag and must match Cargo.toml. Otherwise PACKAGE names the plugin.
set -euo pipefail

scripts=$(cd "$(dirname "$0")" && pwd)
package=${PACKAGE-}
version=

fail() { echo "::error::$*" >&2; exit 1; }

if [[ ${GITHUB_REF_TYPE-} == tag ]]; then
  [[ $GITHUB_REF_NAME =~ ^(.+)-v([0-9].*)$ ]] || fail "$GITHUB_REF_NAME is not a plugin release tag"
  tagged=${BASH_REMATCH[1]}
  version=${BASH_REMATCH[2]}
  [[ -z $package || $package == "$tagged" ]] || fail "Tag $GITHUB_REF_NAME does not belong to $package"
  package=$tagged
fi

manifest=$(cargo metadata --no-deps --format-version 1 |
  jq -c --arg name "$package" '.packages[] | select(.name == $name)')
[[ -n $manifest ]] || fail "Unknown package: $package"

actual=$(jq -r .version <<<"$manifest")
[[ -z $version || $version == "$actual" ]] || fail "The tag says $version but $package is $actual"

for field in description license repository; do
  jq -e --arg field "$field" '.[$field] // "" | . != ""' <<<"$manifest" >/dev/null ||
    fail "$package has no $field in Cargo.toml"
done
jq -e 'any(.targets[]; .name == $package and (.kind | index("bin")))' \
  --arg package "$package" <<<"$manifest" >/dev/null || fail "$package has no binary named $package"

matrix=$(jq -c --slurpfile runners "$scripts/targets.json" '
  { include: [(.metadata.ci["release-targets"] // [])[]
    | { target: ., runner: ($runners[0][.] // error("no runner is defined for \(.)")) }] }' <<<"$manifest")
[[ $matrix != '{"include":[]}' ]] || fail "$package declares no release-targets, so it is not ready for release"

printf 'package=%s\nversion=%s\nmatrix=%s\n' "$package" "$actual" "$matrix"
