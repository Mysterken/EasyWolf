#!/usr/bin/env bash
# Runs the tests of the workspace on a machine that has the reference games (.targets/) and fails
# when a test that needs them skipped.
#
# A test that finds no game returns early and counts as passed, so a normal run cannot tell a
# skipped test from a real one. Every such test says so on stderr ("skipped: ... not found"); this
# script runs the tests with their output shown, one at a time (threads would interleave the lines),
# and fails on every "skipped" line that tools/corpus_allowed_skips.txt (a regular expression per
# line, the reason in a comment above it) does not allow. The self-hosted `corpus` runner of ci.yml and `just test-corpus` use it.
#
#   tools/test_corpus.sh [CARGO TEST ARGS...]      extra arguments go to `cargo test`
#
# CORPUS_LOG  file that keeps the whole test output (default: a temporary file, removed at the end).
set -euo pipefail
cd "$(dirname "$0")/.."

[ -d .targets ] || { echo "test_corpus: no .targets/ here: link or copy the reference games first" >&2; exit 1; }

log="${CORPUS_LOG:-$(mktemp)}"
[ -n "${CORPUS_LOG:-}" ] || trap 'rm -f "$log"' EXIT

status=0
# wolf-android is tested in its own CI job and wolf-web needs a browser; the others run here.
tools/cargo-slot.sh cargo test --workspace --exclude wolf-android --exclude wolf-web --lib --tests "$@" \
    --no-fail-fast -- --nocapture --test-threads=1 >"$log" 2>&1 || status=$?

# A checkout with core.autocrlf keeps the list in CRLF: drop the carriage returns, or no pattern matches.
allowed=$(tr -d '\r' <tools/corpus_allowed_skips.txt | grep -vE '^[[:space:]]*(#|$)' | paste -sd'|' -)
skipped=$(grep -E '(^|\.\.\. )skipped[: ]' "$log" | sort | uniq -c | sort -rn || true)
if [ -n "$allowed" ]; then
    skipped=$(printf '%s\n' "$skipped" | grep -Ev "$allowed" || true)
fi

grep -E '^test result:|^error' "$log" | sort | uniq -c | sort -rn | head -20 || true
if [ "$status" -ne 0 ]; then
    echo "test_corpus: the tests failed (cargo test exit code $status); the failures:" >&2
    grep -E '^test .* FAILED|panicked at' "$log" | head -40 >&2 || true
    exit "$status"
fi
if [ -n "$(printf '%s' "$skipped" | tr -d '[:space:]')" ]; then
    echo "test_corpus: tests skipped for want of data (count, message):" >&2
    printf '%s\n' "$skipped" >&2
    echo "test_corpus: provide the data, or allow a skip that cannot be avoided in tools/corpus_allowed_skips.txt" >&2
    exit 1
fi
echo "test_corpus: every test ran, none skipped"
