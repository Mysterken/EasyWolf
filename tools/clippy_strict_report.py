#!/usr/bin/env python3
"""
tools/clippy_strict_report.py

Summarise the clippy warnings of `just lint-strict`. It reads `cargo clippy --message-format json`
on stdin and prints, per crate, how many warnings each clippy lint raised. It is a report, not a
gate: the exit status is 0 whatever the count, so the stricter lints can be adopted one crate at a
time (a lint that reaches 0 in a crate moves to `[workspace.lints.clippy]`).
"""

import collections
import json
import sys


def count_lints(lines):
    """{crate: {lint: count}} of the clippy warnings in cargo's JSON message lines."""
    counts = collections.defaultdict(collections.Counter)
    for line in lines:
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("reason") != "compiler-message":
            continue
        message = event.get("message") or {}
        code = (message.get("code") or {}).get("code") or ""
        if message.get("level") != "warning" or not code.startswith("clippy::"):
            continue
        counts[event.get("target", {}).get("name", "?")][code] += 1
    return counts


def render(counts):
    if not counts:
        return "lint-strict: no warning."
    out = []
    grand = 0
    for crate in sorted(counts):
        total = sum(counts[crate].values())
        grand += total
        out.append(f"{crate}: {total} warnings")
        for lint, n in counts[crate].most_common():
            out.append(f"  {n:6}  {lint}")
    out.append(f"total: {grand} warnings")
    return "\n".join(out)


def main():
    print(render(count_lints(sys.stdin)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
