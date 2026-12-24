#!/usr/bin/env bash
# Selects the packages CI must validate and prints a GitHub Actions job matrix.
#
#   affected.sh --base <commit>   packages affected by changes since <commit>
#   affected.sh --package <name>  one package
#   affected.sh --all             every package
#
# The working tree is compared, so it can also be run locally before committing.
# Reasons go to stderr. Requires git, cargo and jq.
set -euo pipefail

scripts=$(cd "$(dirname "$0")" && pwd)
cd "$(git rev-parse --show-toplevel)"

note() { printf '%s\n' "$*" >&2; }

members=$(cargo metadata --no-deps --format-version 1 | jq -c '
  (.workspace_root | gsub("\\\\"; "/")) as $root
  | [.packages[] | {
      name,
      dir: (.manifest_path | gsub("\\\\"; "/") | ltrimstr($root + "/") | rtrimstr("/Cargo.toml")),
      targets: (["x86_64-unknown-linux-gnu"] + (.metadata.ci["check-targets"] // []) | unique)
    }]')

# Empty when Cargo.lock cannot be analyzed.
lock=$(jq -R -s -c -f "$scripts/lockfile.jq" Cargo.lock) || lock=

# Prints one selected package name per line.
affected_since() {
  local base=$1 changed path referrers old_lock=$lock

  # --no-renames reports both sides of a move.
  changed=$(git diff --name-only --no-renames "$base" --) || return

  # Documentation is not built, unless Rust source embeds or reads it.
  while IFS= read -r path; do
    [[ $path =~ ^([^/]+/)?([^/]+\.md|LICENSE[^/]*)$ ]] || continue
    referrers=$(git grep -l -F -e "$(basename "$path")" -- '*.rs') || continue
    changed+=$'\n'$referrers
  done <<<"$changed"

  if grep -qx 'Cargo.lock' <<<"$changed"; then
    old_lock=$(git show "$base:Cargo.lock" | jq -R -s -c -f "$scripts/lockfile.jq") || old_lock=
  fi
  if [[ -z $lock || -z $old_lock ]]; then
    note 'Cargo.lock could not be analyzed: selecting every package'
    jq -r '.[].name' <<<"$members"
    return
  fi

  jq -n -r --rawfile changed <(printf '%s' "$changed") --argjson members "$members" \
    --slurpfile locks <(printf '%s\n' "$lock" "$old_lock") '
    ($locks[0]) as $lock | ($locks[1]) as $old_lock |
    def owner: . as $path | first($members[] | select(.dir as $dir | $path | startswith($dir + "/")) | .name) // null;
    def docs: test("^([^/]+/)?([^/]+\\.md|LICENSE[^/]*)$");
    def ignored:
      docs or . == ".gitignore" or . == "Cargo.lock"
      or (startswith(".github/")
          and (test("^\\.github/(workflows/ci\\.yml$|scripts/(?!verify-release)|actions/)") | not));

    [$changed | split("\n")[] | select(. != "" and (ignored | not)) | { path: ., owner: owner }] as $files
    | [$files[] | select(.owner == null) | .path] as $shared
    | [$files[].owner | values] as $direct
    | $members[] | .name as $name
    | if $shared != [] then "shared change (\($shared[0]))"
      elif $direct | index($name) then "changed files"
      elif $lock[$name] == null then "missing from Cargo.lock"
      elif $lock[$name] != $old_lock[$name] then "changed dependencies"
      elif any($lock[$name][]; .[2] == "" and (.[0] | IN($direct[]))) then "depends on a changed package"
      else empty end
    | "\($name)\t\(.)"' |
    while IFS=$'\t' read -r name reason; do
      note "$name: $reason"
      printf '%s\n' "$name"
    done
}

case "$#:${1-}" in
  1:--all) selected=$(jq -r '.[].name' <<<"$members") ;;
  2:--package)
    selected=$2
    jq -e --arg name "$2" 'any(.[]; .name == $name)' <<<"$members" >/dev/null ||
      { note "Unknown package: $2"; exit 1; }
    ;;
  2:--base) selected=$(affected_since "$2") ;;
  *) note 'Usage: affected.sh --base <commit> | --package <name> | --all'; exit 2 ;;
esac

# The cache key covers only the external crates this package uses, so another
# plugin's dependency change does not invalidate it. Empty means nothing to cache.
while IFS= read -r name; do
  [[ -n $name ]] || continue
  external=$(jq -c --arg name "$name" '[.[$name][]? | select(.[2] != "")]' <<<"${lock:-null}")
  key=
  [[ $external == '[]' ]] || key=$name-$(git hash-object --stdin <<<"$external")
  jq -n -c --arg name "$name" --arg key "$key" --argjson members "$members" \
    --slurpfile runners "$scripts/targets.json" '
    $members[] | select(.name == $name) | .targets[]
    | { package: $name, target: ., "cache-key": $key,
        runner: ($runners[0][.] // error("no runner is defined for \(.)")) }'
done <<<"$selected" | jq -s -c '{ include: . }'
