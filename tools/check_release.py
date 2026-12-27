#!/usr/bin/env python3
"""Checks of a release, run by .github/workflows/release.yml.

    check_release.py files DIR     DIR holds every file of .github/release-files.txt, and no other
    check_release.py version TAG   TAG names the version built into the programs

The tag is `v` and the version of the program crates: `v0.1.1` for version 0.1.1. A pre-release
tag, `v0.1.1-rc1`, is a candidate of 0.1.1 and takes crates at 0.1.1 (or at 0.1.1-rc1 exactly), so
that trying a release needs no version change before the final tag.
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FILE_LIST = ROOT / ".github" / "release-files.txt"


def expected_files(file_list: Path = FILE_LIST) -> list[str]:
    """The names of the list: its lines that are neither empty nor a comment."""
    lines = (line.strip() for line in file_list.read_text(encoding="utf-8").splitlines())
    return [line for line in lines if line and not line.startswith("#")]


def file_errors(directory: Path, expected: list[str]) -> list[str]:
    """What keeps `directory` from being the release: missing, empty and unlisted files."""
    found = {path.name: path for path in directory.iterdir()}
    errors = [f"missing: {name}" for name in expected if name not in found]
    for name, path in sorted(found.items()):
        if name not in expected:
            errors.append(f"not in {FILE_LIST.name}: {name}")
        elif not path.is_file() or path.stat().st_size == 0:
            errors.append(f"empty or not a file: {name}")
    return errors


# The crates whose version a released file reports.
PROGRAM_CRATES = ("wolf-desktop", "wolf-android", "wolf-web", "wolf-host")
TAG_PATTERN = re.compile(r"v(?P<base>\d+\.\d+\.\d+)(?P<pre>-[0-9A-Za-z.-]+)?")


def crate_versions(metadata: dict | None = None) -> dict[str, str]:
    """The version of each program crate, as `cargo metadata` resolves it (inherited ones too)."""
    if metadata is None:
        command = ["cargo", "metadata", "--no-deps", "--format-version", "1"]
        output = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout
        metadata = json.loads(output)
    return {p["name"]: p["version"] for p in metadata["packages"] if p["name"] in PROGRAM_CRATES}


def version_errors(tag: str, versions: dict[str, str]) -> list[str]:
    """What keeps `tag` from naming the version of the program crates."""
    match = TAG_PATTERN.fullmatch(tag)
    if match is None:
        return [f"the tag {tag!r} is not vX.Y.Z or vX.Y.Z-<pre-release>"]
    accepted = {tag[1:], match["base"]}
    errors = [f"no crate {name} in the workspace" for name in PROGRAM_CRATES if name not in versions]
    errors += [
        f"the tag {tag} does not match {name} {version} (expected {match['base']})"
        for name, version in versions.items()
        if version not in accepted
    ]
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("files").add_argument("directory", type=Path)
    commands.add_parser("version").add_argument("tag")
    args = parser.parse_args(argv)

    if args.command == "files":
        expected = expected_files()
        errors = file_errors(args.directory, expected)
        ok = f"All {len(expected)} release files are present."
    else:
        errors = version_errors(args.tag, crate_versions())
        ok = f"The tag {args.tag} matches the version of {', '.join(PROGRAM_CRATES)}."
    for error in errors:
        print(f"::error::{error}")
    if not errors:
        print(ok)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
