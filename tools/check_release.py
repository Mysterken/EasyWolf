#!/usr/bin/env python3
"""Checks of a release, run by .github/workflows/release.yml.

    check_release.py files DIR   DIR holds every file of .github/release-files.txt, and no other
"""

import argparse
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


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("files").add_argument("directory", type=Path)
    args = parser.parse_args(argv)

    expected = expected_files()
    errors = file_errors(args.directory, expected)
    ok = f"All {len(expected)} release files are present."
    for error in errors:
        print(f"::error::{error}")
    if not errors:
        print(ok)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
