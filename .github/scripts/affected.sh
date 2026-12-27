#!/usr/bin/env bash
# affected.sh --base <commit> | --package <plugin> | --all
# Compare the working tree to the chosen base, including both sides of moves.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
exec node .github/scripts/affected.mjs "$@"
