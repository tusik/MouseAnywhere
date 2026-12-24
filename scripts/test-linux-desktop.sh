#!/usr/bin/env bash
# Surface isolated desktop failures in the public Actions summary.
set -euo pipefail
log=$(mktemp)
trap 'rm -f "$log"' EXIT
timeout 60s "$@" 2>&1 | tee "$log" || {
    tail -40 "$log" | sed 's/^/    /' >> "$GITHUB_STEP_SUMMARY"
    exit 1
}
