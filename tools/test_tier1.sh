#!/usr/bin/env bash
# Tier 1 of the test pyramid: runs the workspace tests with no game data at all
# (EASYWOLF_FIXTURES=/nonexistent) and fails when a test skipped for a reason other than a missing
# official sample.
#
# `just check` is meant to pass on a clean checkout. A test that reads a sample game (Tier 2) skips
# there and counts as passed, which is allowed; a test of an engine invariant must build its data in
# memory and never skip. Every skip prints "skipped: ... <role>/<path> ..." on stderr, so this
# script runs the tests with their output shown and accepts only the skip lines that name
# `sample_ja/` or `sample_en/` (and those tools/samples_allowed_skips.txt allows: a missing system
# SoundFont, a broken container a test builds on purpose).
#
#   tools/test_tier1.sh [CARGO TEST ARGS...]      extra arguments go to `cargo test`
#
# TIER1_LOG  file that keeps the whole test output (default: a temporary file, removed at the end).
set -euo pipefail
cd "$(dirname "$0")/.."

log="${TIER1_LOG:-$(mktemp)}"
[ -n "${TIER1_LOG:-}" ] || trap 'rm -f "$log"' EXIT

status=0
EASYWOLF_FIXTURES=/nonexistent tools/cargo-slot.sh cargo test --workspace --lib --tests --examples "$@" \
    --no-fail-fast -- --nocapture >"$log" 2>&1 || status=$?

allowed=$(tr -d '\r' <tools/samples_allowed_skips.txt | grep -vE '^[[:space:]]*(#|$)' | paste -sd'|' -)
pattern="sample_(ja|en)/"
[ -z "$allowed" ] || pattern="$pattern|$allowed"
skipped=$(grep -E '(^|\.\.\. )skipped[: ]' "$log" | grep -Ev "$pattern" | sort | uniq -c | sort -rn || true)

grep -E '^test result:|^error' "$log" | sort | uniq -c | sort -rn | head -20 || true
if [ "$status" -ne 0 ]; then
    echo "test_tier1: the tests failed (cargo test exit code $status); the failures:" >&2
    grep -E '^test .* FAILED|panicked at' "$log" | head -40 >&2 || true
    exit "$status"
fi
if [ -n "$(printf '%s' "$skipped" | tr -d '[:space:]')" ]; then
    echo "test_tier1: tests skipped without game data that are not sample-game (Tier 2) tests:" >&2
    printf '%s\n' "$skipped" >&2
    echo "test_tier1: a Tier 1 test builds its data in memory; move a real-game read to sample_ja / sample_en" >&2
    exit 1
fi
echo "test_tier1: no game data, no unexpected skip"
