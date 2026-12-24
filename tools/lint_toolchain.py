#!/usr/bin/env python3
"""
tools/lint_toolchain.py

Fails when a place that states the Rust version disagrees with rust-toolchain.toml, or when a
workflow or a doc installs another stable toolchain beside it.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (file, pattern whose one group is the version, True for the full x.y.z form, False for x.y)
STATED = [
    ("Cargo.toml", r'^rust-version = "([^"]*)"', False),
    ("crates/wolf-plugin/Cargo.toml", r'^rust-version = "([^"]*)"', False),
    ("Dockerfile", r"^ARG RUST_VERSION=(\S+)", True),
    ("README.md", r"badge/rust-([\d.]+)%2B", False),
    ("docs/public/tutorials/building_from_source.md", r"\*\*Rust ([\d.]+)\*\*", True),
]

# What picks a toolchain of its own. Nightly jobs (Miri, fuzzing) are meant to.
ANOTHER = re.compile(
    r"dtolnay/rust-toolchain@(?!\S+ +# nightly\b)|rustup (default|update)\b|toolchain: *stable\b"
)


def problems(root):
    """One line for each disagreement under `root`."""
    pin = re.search(
        r'^channel = "(\d+\.\d+\.\d+)"',
        (root / "rust-toolchain.toml").read_text(encoding="utf-8"),
        re.MULTILINE,
    )
    if not pin:
        return ['rust-toolchain.toml: channel is not a "x.y.z" version']
    full = pin.group(1)
    found = []
    for name, pattern, patch in STATED:
        want = full if patch else full.rsplit(".", 1)[0]
        said = re.findall(pattern, (root / name).read_text(encoding="utf-8"), re.MULTILINE)
        if not said:
            found.append(f"{name}: states no Rust version, expected {want}")
        found += [f"{name}: says Rust {other}, expected {want}" for other in said if other != want]
    others = [
        *root.glob(".github/workflows/*.yml"),
        *root.glob("docs/public/**/*.md"),
        root / "CONTRIBUTING.md",
        root / "Dockerfile",
    ]
    for path in sorted(p for p in others if p.is_file()):
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if ANOTHER.search(line):
                name = path.relative_to(root).as_posix()
                found.append(f"{name}:{number}: picks a toolchain beside rust-toolchain.toml")
    return found


def main():
    found = problems(ROOT)
    for line in found:
        print(line, file=sys.stderr)
    if found:
        return 1
    print("lint_toolchain: clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
