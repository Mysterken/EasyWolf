#!/usr/bin/env bash
# Tier 2 of the test pyramid: runs the workspace tests on a machine that has the official
# sample games (`just setup-samples`) and fails when any test skipped for want of data.
#
# A test that finds no sample returns early and counts as passed, so a normal run cannot tell a
# skipped test from a real one. Every such test says so on stderr ("skipped: ... not frozen"); this
# script runs the tests with their output shown, one at a time (threads would interleave the lines),
# and fails on every "skipped" line that tools/samples_allowed_skips.txt (a regular expression per
# line, the reason in a comment above it) does not allow. With the samples installed there is no
# missing-data skip to allow. `just test-samples` and the CI job of .github/workflows/samples.yml
# use it. Only counts, test names, places of panics and skip lines are printed, never what a test
# wrote about a game: that job's log is public.
#
#   tools/test_samples.sh [CARGO TEST ARGS...]      extra arguments go to `cargo test`
#
# SAMPLES_LOG  file that keeps the whole test output (default: a temporary file, removed at the end).
set -euo pipefail
cd "$(dirname "$0")/.."

for role in sample_ja sample_en sample_v224; do
    [ -d ".targets/fixtures/$role" ] || {
        echo "test_samples: .targets/fixtures/$role is missing: run 'just setup-samples' first" >&2
        exit 1
    }
done
# The pinned releases, unchanged since they were frozen: a hand-edited or re-released sample
# fails here with its name instead of as a parser error in some test.
python3 tools/setup_samples.py --verify >/dev/null || {
    python3 tools/setup_samples.py --verify >&2 || true
    exit 1
}

log="${SAMPLES_LOG:-$(mktemp)}"
[ -n "${SAMPLES_LOG:-}" ] || trap 'rm -f "$log"' EXIT

status=0
# wolf-android is tested in its own CI job and wolf-web needs a browser; the others run here.
tools/cargo-slot.sh cargo test --workspace --exclude wolf-android --exclude wolf-web --lib --tests "$@" \
    --no-fail-fast -- --nocapture --test-threads=1 >"$log" 2>&1 || status=$?

# The counting is awk's, not `sort | uniq`: a shell started from PowerShell finds Windows' own
# `sort` first, which fails on these options.
count_lines() { awk 'NF { n[$0]++ } END { for (line in n) printf "%7d %s\n", n[line], line }'; }
# grep, with "no line matched" as success; any other failure ends the script.
matching() { grep "$@" || [ $? -eq 1 ]; }

results=$(matching -E '^test result:|^error' "$log")
printf '%s\n' "$results" | count_lines
if [ "$status" -ne 0 ]; then
    echo "test_samples: the tests failed (cargo test exit code $status); the failures:" >&2
    grep -E '^test .* FAILED|panicked at' "$log" | head -40 >&2 || true
    exit "$status"
fi
# "None skipped" is said only after a check that ran: a log that has test results, read without error.
case "$results" in
    *"test result:"*) ;;
    *) echo "test_samples: the log holds no test result, so nothing was checked" >&2; exit 1 ;;
esac
# A checkout with core.autocrlf keeps the list in CRLF: drop the carriage returns, or no pattern matches.
allowed=$(tr -d '\r' <tools/samples_allowed_skips.txt | awk '!/^[[:space:]]*(#|$)/ { printf "%s%s", sep, $0; sep = "|" }')
skipped=$(matching -E '(^|\.\.\. )skipped[: ]' "$log")
if [ -n "$allowed" ] && [ -n "$skipped" ]; then
    skipped=$(printf '%s\n' "$skipped" | matching -Ev "$allowed")
fi
if [ -n "$skipped" ]; then
    echo "test_samples: tests skipped for want of data (count, message):" >&2
    printf '%s\n' "$skipped" | count_lines >&2
    echo "test_samples: a missing sample is installed with 'just setup-samples'; a skip no data avoids is allowed in tools/samples_allowed_skips.txt" >&2
    exit 1
fi
echo "test_samples: every test ran, none skipped"
