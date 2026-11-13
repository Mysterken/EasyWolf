#!/usr/bin/env python3
"""Run only the tests a change can affect.

    python3 tools/test_changed.py              # uncommitted + committed-since-merge-base changes
    python3 tools/test_changed.py --base HEAD~1
    python3 tools/test_changed.py --dry-run    # print the command, run nothing

A changed file maps to its crate; the crate's reverse dependencies are added, because a change in
wolf-core can break wolf-host's tests (disable with --no-rdeps). When only integration-test files
changed (crates/<c>/tests/it/<m>.rs, one module of the crate's `it` binary, or crates/<c>/tests/<t>.rs,
a binary of its own), just those modules or binaries run. Files outside crates/ that cannot
change a test result (docs, tools, justfile, *.md) select nothing; a Cargo.toml, Cargo.lock,
rust-toolchain or .cargo change selects the whole workspace.
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORKSPACE_WIDE = re.compile(r"^(Cargo\.toml|Cargo\.lock|rust-toolchain(\.toml)?|\.cargo/)")
NO_EFFECT = re.compile(r"^(docs/|\.config/|tools/|fuzz/|\.github/|\.claude/|.*\.md$|justfile$|CLAUDE\.md$|STATUS\.md$)")


def run(*args: str) -> str:
    return subprocess.run(args, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def changed_files(base: str | None) -> set[str]:
    files = set(run("git", "diff", "--name-only", "HEAD").split())
    files |= set(run("git", "ls-files", "--others", "--exclude-standard").split())
    if base is None:
        # Committed work of a branch: everything since it left master.
        for main in ("master", "origin/master"):
            try:
                base = run("git", "merge-base", "HEAD", main).strip()
                break
            except subprocess.CalledProcessError:
                continue
    if base:
        files |= set(run("git", "diff", "--name-only", f"{base}...HEAD").split())
    return files


def workspace() -> dict[str, set[str]]:
    """crate name -> names of the workspace crates that depend on it."""
    meta = json.loads(run("cargo", "metadata", "--no-deps", "--format-version", "1"))
    names = {p["name"] for p in meta["packages"]}
    rdeps: dict[str, set[str]] = {n: set() for n in names}
    for pkg in meta["packages"]:
        for dep in pkg["dependencies"]:
            if dep["name"] in names:
                rdeps[dep["name"]].add(pkg["name"])
    return rdeps


def closure(seed: set[str], rdeps: dict[str, set[str]]) -> set[str]:
    out, todo = set(seed), list(seed)
    while todo:
        for r in rdeps[todo.pop()]:
            if r not in out:
                out.add(r)
                todo.append(r)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", help="git revision to diff against (default: merge-base with master)")
    ap.add_argument("--no-rdeps", action="store_true", help="test only the crates that changed")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("extra", nargs="*", help="arguments passed on to nextest (after --)")
    args = ap.parse_args()

    rdeps = workspace()
    files = changed_files(args.base)
    crates: set[str] = set()
    tests: dict[str, set[str]] = {}  # crate -> nextest filtersets, while only tests changed there
    src_changed: set[str] = set()
    for f in sorted(files):
        if WORKSPACE_WIDE.match(f):
            crates |= set(rdeps)
            src_changed |= set(rdeps)
            continue
        m = re.match(r"^crates/([^/]+)/(.*)$", f)
        if not m or m.group(1) not in rdeps:
            if not NO_EFFECT.match(f):
                print(f"note: {f} is outside the crates and not known to be test-neutral", file=sys.stderr)
            continue
        crate, rest = m.groups()
        crates.add(crate)
        module = re.match(r"^tests/it/([^/]+?)(?:\.rs|/.*)$", rest)
        binary = re.match(r"^tests/([^/]+)\.rs$", rest)
        if module and module.group(1) not in ("main", "common"):
            # One module of the merged binary: its tests are named `<module>::<test>`.
            sel = f"package({crate}) & binary(it) & test({module.group(1)}::)"
            tests.setdefault(crate, set()).add(sel)
        elif rest.startswith("tests/it/"):
            # main.rs lists the modules: the whole merged binary.
            tests.setdefault(crate, set()).add(f"package({crate}) & binary(it)")
        elif binary:
            tests.setdefault(crate, set()).add(f"package({crate}) & binary({binary.group(1)})")
        elif not rest.endswith(".md"):
            src_changed.add(crate)

    if not crates:
        print("no test-relevant change: nothing to run")
        return 0

    selected = set(crates) if args.no_rdeps else closure(src_changed, rdeps) | crates
    cmd = ["cargo", "nextest", "run", "--no-tests=pass"]
    if selected <= set(tests) and not (src_changed & selected):
        # Only integration-test files changed: run those modules or binaries alone.
        filterset = " | ".join(f"({t})" for ts in tests.values() for t in sorted(ts))
        cmd += ["-E", filterset]
    else:
        for c in sorted(selected):
            cmd += ["-p", c]
    cmd += args.extra
    print("+", " ".join(cmd), file=sys.stderr)
    if args.dry_run:
        return 0
    return subprocess.run(cmd, cwd=ROOT).returncode


if __name__ == "__main__":
    sys.exit(main())
