#!/usr/bin/env python3
"""Fails when git does not mark a script as executable.

A script is a tracked `*.sh` file, a git hook, or a file whose first line names an interpreter
(`#!/...`). Linux and macOS refuse to start one that is not executable. The mode is read from git,
so the check also works on Windows. Fix: `git update-index --chmod=+x <path>`.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# `#![...]` opens a Rust file, not a script.
INTERPRETER = re.compile(rb"#![ \t]*/")


def not_executable(root=ROOT):
    """The tracked scripts under `root` that git stores without the executable bit."""
    listed = subprocess.run(
        ["git", "ls-files", "--stage", "-z"], cwd=root, check=True, capture_output=True
    ).stdout.decode("utf-8")
    found = []
    for entry in filter(None, listed.split("\0")):
        meta, path = entry.split("\t", 1)
        if meta.split()[0] != "100644":
            continue
        script = path.endswith(".sh") or path.startswith(".githooks/")
        file = Path(root) / path
        if not script and file.is_file():
            with file.open("rb") as handle:
                script = INTERPRETER.match(handle.read(64)) is not None
        if script:
            found.append(path)
    return found


def main():
    found = not_executable()
    for path in found:
        print(f"{path}: a script that is not executable (git update-index --chmod=+x {path})")
    if found:
        return 1
    print("lint_exec_bits: clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
