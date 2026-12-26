#!/usr/bin/env bash
# Read-only planning. Only validated job outputs go to stdout.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
exec node .github/scripts/release/run.mjs plan
