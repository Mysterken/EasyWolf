#!/usr/bin/env python3
"""
tools/freeze_fixtures.py

Freezes the reference-game data the tests read.

The tests that need a real game read `.targets/fixtures/<role>/...` and nothing else. This
script makes that folder: it copies the files that tools/fixtures.toml lists out of the
reference games of `.targets/`, makes the copies read-only, and writes two lists of them:

  .targets/fixtures/MANIFEST.sha256   `sha256sum -c` format: <sha256>  <role>/<path>
  .targets/fixtures/MANIFEST.stat     <size> <mtime_ns> <role>/<path>, the cheap check the tests
                                      make first (they hash a file only when its size or time
                                      differ from this list)

A game run rewrites its own `Save/` folder, and an alias such as `wolf_game` can be pointed at
another game; neither reaches the frozen copies. The live folders are only read, never written
or deleted.

    python3 tools/freeze_fixtures.py                  freeze what is missing, change nothing else
    python3 tools/freeze_fixtures.py --refresh [ROLE...]   replace the frozen roles (all of them
                                                      without a name) with a fresh copy
    python3 tools/freeze_fixtures.py --verify         hash every frozen file against the manifest
    python3 tools/freeze_fixtures.py --list           the roles, their files and sizes

Exit status: 0 done, 1 a frozen file differs from the manifest (--verify) or a source is
missing, 2 usage error.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import stat
import sys
import tomllib
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / "tools" / "fixtures.toml"
FIXTURES_NAME = "fixtures"
MANIFEST = "MANIFEST.sha256"
STAT_LIST = "MANIFEST.stat"
CHUNK = 1 << 20


@dataclass(frozen=True)
class Role:
    name: str
    source: str
    include: tuple[str, ...]
    exclude: tuple[str, ...]


def load_config(path: Path) -> tuple[list[Role], list[str]]:
    """The roles to freeze and the live names (see tools/fixtures.toml)."""
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    roles = [
        Role(
            name=entry["name"],
            source=entry["source"],
            include=tuple(entry["include"]),
            exclude=tuple(entry.get("exclude", ())),
        )
        for entry in data.get("role", [])
    ]
    names = [role.name for role in roles]
    if len(set(names)) != len(names):
        raise ValueError("fixtures.toml: a role name is used twice")
    live = list(data.get("live", {}).get("folders", []))
    clash = sorted(set(names) & set(live))
    if clash:
        raise ValueError(f"fixtures.toml: a role is named like a live folder: {clash}")
    return roles, live


def pattern_regex(pattern: str) -> re.Pattern[str]:
    """`*` matches within one path part, `**` across parts; the rest is literal."""
    out: list[str] = []
    i = 0
    while i < len(pattern):
        if pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif pattern[i] == "*":
            out.append("[^/]*")
            i += 1
        elif pattern[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(pattern[i]))
            i += 1
    return re.compile("".join(out) + r"\Z")


def selected(role: Role, relative: str) -> bool:
    included = any(pattern_regex(p).match(relative) for p in role.include)
    return included and not any(pattern_regex(p).match(relative) for p in role.exclude)


def source_files(targets: Path, role: Role) -> list[str]:
    """The files of the role's source that the role freezes, as `/` paths relative to it. A
    symbolic link inside a game is not followed."""
    base = (targets / role.source).resolve()
    if not base.is_dir():
        raise FileNotFoundError(f"{role.name}: source {targets / role.source} is not a folder")
    found: list[str] = []
    for folder, dirs, files in os.walk(base, followlinks=False):
        dirs.sort()
        for name in sorted(files):
            full = Path(folder) / name
            if full.is_symlink():
                continue
            relative = full.relative_to(base).as_posix()
            if selected(role, relative):
                found.append(relative)
    return found


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while block := handle.read(CHUNK):
            digest.update(block)
    return digest.hexdigest()


def read_manifest(fixtures: Path) -> dict[str, str]:
    """`{role/path: sha256}` of the manifest, empty when there is none."""
    entries: dict[str, str] = {}
    manifest = fixtures / MANIFEST
    if manifest.is_file():
        for line in manifest.read_text(encoding="utf-8").splitlines():
            digest, _, path = line.partition("  ")
            if digest and path:
                entries[path] = digest
    return entries


def read_stats(fixtures: Path) -> dict[str, tuple[int, int]]:
    """`{role/path: (size, mtime_ns)}` of the stat list, empty when there is none."""
    entries: dict[str, tuple[int, int]] = {}
    listing = fixtures / STAT_LIST
    if listing.is_file():
        for line in listing.read_text(encoding="utf-8").splitlines():
            size, mtime, path = line.split(" ", 2)
            entries[path] = (int(size), int(mtime))
    return entries


def write_lists(
    fixtures: Path, hashes: dict[str, str], stats: dict[str, tuple[int, int]]
) -> None:
    """Rewrites both lists, sorted, through a temporary file each."""
    for name, lines in (
        (MANIFEST, [f"{hashes[path]}  {path}" for path in sorted(hashes)]),
        (STAT_LIST, [f"{stats[path][0]} {stats[path][1]} {path}" for path in sorted(stats)]),
    ):
        temporary = fixtures / (name + ".tmp")
        temporary.write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8")
        os.replace(temporary, fixtures / name)


def make_read_only(path: Path) -> None:
    path.chmod(path.stat().st_mode & ~(stat.S_IWUSR | stat.S_IWGRP | stat.S_IWOTH))


def make_writable(path: Path) -> None:
    path.chmod(path.stat().st_mode | stat.S_IWUSR)


def seal_role(fixtures: Path, role: str) -> None:
    """Takes the write permission off every folder of a frozen role (its files lost it as they
    were copied), so that a game run on a fixture cannot leave a `Save/` folder in it."""
    base = fixtures / role
    if not base.is_dir():
        return
    folders = [Path(folder) for folder, _dirs, _files in os.walk(base)]
    for folder in reversed(folders):
        make_read_only(folder)


def open_role(fixtures: Path, role: str) -> None:
    """Gives the folders of a frozen role their write permission back, to add files to it."""
    base = fixtures / role
    if base.is_dir():
        for folder, _dirs, _files in os.walk(base):
            make_writable(Path(folder))


def remove_role(fixtures: Path, role: str) -> None:
    """Deletes the frozen copy of `role`, and only that: the target is checked to lie inside
    the fixtures folder first."""
    target = (fixtures / role).resolve()
    if target.parent != fixtures.resolve() or not target.exists():
        return
    open_role(fixtures, role)
    # Windows refuses to delete a read-only file, where POSIX only looks at the folder.
    for folder, _dirs, names in os.walk(target):
        for name in names:
            make_writable(Path(folder) / name)
    shutil.rmtree(target)


def freeze_role(
    targets: Path,
    fixtures: Path,
    role: Role,
    refresh: bool,
    hashes: dict[str, str],
    stats: dict[str, tuple[int, int]],
) -> tuple[int, int]:
    """Copies the files of `role` that are not frozen yet (all of them after a refresh).
    Returns (files copied, files already frozen)."""
    prefix = role.name + "/"
    # Read the source first: a missing one must not cost the frozen copy of a refresh.
    files = source_files(targets, role)
    if refresh:
        remove_role(fixtures, role.name)
        for path in [p for p in hashes if p.startswith(prefix)]:
            del hashes[path]
            stats.pop(path, None)
    base = (targets / role.source).resolve()
    open_role(fixtures, role.name)
    copied = kept = 0
    for relative in files:
        key = prefix + relative
        destination = fixtures / key
        if destination.exists() and key in hashes:
            kept += 1
            continue
        destination.parent.mkdir(parents=True, exist_ok=True)
        if destination.exists():
            destination.chmod(destination.stat().st_mode | stat.S_IWUSR)
        shutil.copy2(base / relative, destination)
        hashes[key] = sha256_of(destination)
        make_read_only(destination)
        info = destination.stat()
        stats[key] = (info.st_size, info.st_mtime_ns)
        copied += 1
    seal_role(fixtures, role.name)
    return copied, kept


def freeze(targets: Path, roles: list[Role], refresh: bool, only: list[str]) -> int:
    fixtures = targets / FIXTURES_NAME
    fixtures.mkdir(exist_ok=True)
    hashes = read_manifest(fixtures)
    stats = read_stats(fixtures)
    chosen = [r for r in roles if not only or r.name in only]
    status = 0
    for role in chosen:
        try:
            copied, kept = freeze_role(targets, fixtures, role, refresh, hashes, stats)
        except FileNotFoundError as error:
            print(f"freeze_fixtures: {error}", file=sys.stderr)
            status = 1
            continue
        print(f"{role.name:18} {copied:6} copied, {kept:6} already frozen")
        write_lists(fixtures, hashes, stats)
    return status


def verify(targets: Path) -> int:
    """Hashes every file the manifest lists, and looks for frozen files it does not list."""
    fixtures = targets / FIXTURES_NAME
    hashes = read_manifest(fixtures)
    if not hashes:
        print(f"freeze_fixtures: no manifest in {fixtures}", file=sys.stderr)
        return 1

    def check(item: tuple[str, str]) -> str | None:
        path, digest = item
        full = fixtures / path
        if not full.is_file():
            return f"missing: {path}"
        return None if sha256_of(full) == digest else f"changed: {path}"

    with ThreadPoolExecutor(max_workers=8) as pool:
        problems = [p for p in pool.map(check, sorted(hashes.items())) if p]
    for folder, _dirs, files in os.walk(fixtures):
        for name in files:
            relative = (Path(folder) / name).relative_to(fixtures).as_posix()
            if relative not in hashes and relative not in (MANIFEST, STAT_LIST):
                problems.append(f"not in the manifest: {relative}")
    for problem in problems:
        print(problem)
    if problems:
        print(f"\nfreeze_fixtures: {len(problems)} problem(s); refresh the role", file=sys.stderr)
        return 1
    print(f"freeze_fixtures: {len(hashes)} files, all as frozen")
    return 0


def listing(targets: Path, roles: list[Role]) -> int:
    hashes = read_manifest(targets / FIXTURES_NAME)
    stats = read_stats(targets / FIXTURES_NAME)
    for role in roles:
        prefix = role.name + "/"
        mine = [p for p in hashes if p.startswith(prefix)]
        size = sum(stats.get(p, (0, 0))[0] for p in mine)
        print(f"{role.name:18} {len(mine):6} files {size / 1e6:9.1f} MB   from {role.source}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Freeze the reference-game data of the tests.")
    parser.add_argument("roles", nargs="*", help="with --refresh: the roles to replace")
    parser.add_argument("--refresh", action="store_true", help="replace frozen roles by a new copy")
    parser.add_argument("--verify", action="store_true", help="hash every frozen file")
    parser.add_argument("--list", action="store_true", help="list the roles and exit")
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--targets", type=Path, default=ROOT / ".targets")
    args = parser.parse_args(argv)

    try:
        roles, _live = load_config(args.config)
    except (OSError, ValueError, KeyError, tomllib.TOMLDecodeError) as error:
        print(f"freeze_fixtures: {error}", file=sys.stderr)
        return 2
    unknown = [name for name in args.roles if name not in {r.name for r in roles}]
    if unknown:
        print(f"freeze_fixtures: no such role: {', '.join(unknown)}", file=sys.stderr)
        return 2
    if args.roles and not args.refresh:
        print("freeze_fixtures: roles are named with --refresh", file=sys.stderr)
        return 2
    if not args.targets.is_dir():
        print(f"freeze_fixtures: no {args.targets}: link or copy the reference games first",
              file=sys.stderr)
        return 2
    if args.verify:
        return verify(args.targets)
    if args.list:
        return listing(args.targets, roles)
    return freeze(args.targets, roles, args.refresh, args.roles)


if __name__ == "__main__":
    sys.exit(main())
