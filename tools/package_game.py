#!/usr/bin/env python3
"""
tools/package_game.py

Bundles a game into a self-contained desktop release,
dist/<name>/, that launches with no arguments or environment:

    dist/<name>/
        wolf-desktop[.exe]   release build of crates/wolf-desktop
        Data/                the game's Data folder (found beside the binary)
        *.sf2                SoundFonts for MIDI music, when the game has any

Then smoke-checks the package: the copied Data matches its source, and the
headless explorer plays the packaged Data for a few ticks with no skipped
opcode, missing asset or hang.

Usage:
    python3 tools/package_game.py --data path/to/Game/Data --out-dir dist
        [--link] [--soundfont FILE] [--max-ticks N] [--no-smoke]
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import release_files  # noqa: E402
TARGETS_DIR = ROOT / ".targets"

# Mirrors the aliases of crates/wolf-tools/src/bin/explore_game/main.rs.
TARGETS = {
    "sample": "wolf_game_v3691_en",
    "v3691": "wolf_game_v3691_en",
    "v200": "v200",
    "v3": "wolf_game_v3733_ja",
    "v3733": "wolf_game_v3733_ja",
    "v3735": "wolf_game_v3735_ja",
    "v300_utf8": "v300_utf8",
    "v2": "wolf_game_v3691_en",
    "v224": "wolf_game_v224z_en",
    "v224z": "wolf_game_v224z_en",
}

BINARY_NAME = "wolf-desktop"


def fail(message):
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)


def run(command):
    print("+ " + " ".join(str(part) for part in command), flush=True)
    return subprocess.run(command, cwd=ROOT)


def build_release_binary():
    """Builds wolf-desktop in release mode and returns the executable's path."""
    command = [
        "cargo", "build", "--release", "-p", "wolf-desktop",
        "--message-format=json-render-diagnostics",
    ]
    print("+ " + " ".join(command), flush=True)
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True)
    if result.returncode != 0:
        fail("cargo build --release -p wolf-desktop failed")
    executable = None
    for line in result.stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            if message["target"]["name"] == BINARY_NAME:
                executable = Path(message["executable"])
    if executable is None or not executable.is_file():
        fail(f"cargo did not report a {BINARY_NAME} executable")
    return executable


def tree_stats(folder):
    """(file count, total bytes) of every file under `folder`."""
    count = size = 0
    for current, _, names in os.walk(folder):
        for name in names:
            count += 1
            size += (Path(current) / name).stat().st_size
    return count, size


def find_soundfonts(game_dir, extra):
    found = sorted(
        path for path in game_dir.iterdir()
        if path.is_file() and path.suffix.lower() == ".sf2"
    )
    if extra:
        found.append(extra)
    return found


def resolve_game(args):
    """The package's name, the game folder and its Data folder: `--data` names the Data folder
    of any game, `--target` a named target in the local game directory."""
    if args.data:
        data_dir = Path(args.data).resolve()
        if not data_dir.is_dir():
            fail(f"{data_dir} is not a folder")
        game_dir = data_dir.parent
        return game_dir.name or "game", game_dir, data_dir
    folder = TARGETS.get(args.target)
    if folder is None:
        fail(f"unknown target '{args.target}' (one of: {', '.join(TARGETS)})")
    game_dir = TARGETS_DIR / folder
    data_dir = game_dir / "Data"
    if not data_dir.is_dir():
        fail(f"{data_dir} not found; the target game is not in .targets/ (give --data DIR)")
    return args.target, game_dir, data_dir


def package(args):
    name, game_dir, data_dir = resolve_game(args)
    if args.soundfont and not args.soundfont.is_file():
        fail(f"SoundFont {args.soundfont} not found")

    executable = build_release_binary()

    out_dir = Path(args.out_dir)
    if not out_dir.is_absolute():
        out_dir = ROOT / out_dir
    package_dir = out_dir / name
    if package_dir.is_symlink() or package_dir.is_file():
        package_dir.unlink()
    elif package_dir.exists():
        shutil.rmtree(package_dir)
    package_dir.mkdir(parents=True)

    shutil.copy2(executable, package_dir / executable.name)
    release_files.report(data_dir, args.include_saves)
    if not args.link:
        shutil.copytree(data_dir, package_dir / "Data",
                        ignore=release_files.ignore(data_dir, args.include_saves))
    elif release_files.holds_left_out(data_dir, args.include_saves):
        # A link to the whole folder would carry them: one link per file instead.
        release_files.link_tree(data_dir, package_dir / "Data", args.include_saves)
    else:
        (package_dir / "Data").symlink_to(data_dir.resolve(), target_is_directory=True)
    soundfonts = find_soundfonts(game_dir, args.soundfont)
    for soundfont in soundfonts:
        shutil.copy2(soundfont, package_dir / soundfont.name)

    count, size = tree_stats(package_dir / "Data")
    print(f"Packaged {name}: {package_dir}")
    print(f"  binary:     {executable.name}")
    print(f"  Data:       {count} files, {size / 1e6:.1f} MB"
          f"{' (linked)' if args.link else ''}")
    print(f"  SoundFonts: {', '.join(s.name for s in soundfonts) or 'none'}")

    if not args.no_smoke:
        smoke_check(package_dir, data_dir, args)
    print(f"OK: {package_dir}")


def smoke_check(package_dir, source_data, args):
    # 1. The package holds exactly the source Data.
    packaged = tree_stats(package_dir / "Data")
    skip = release_files.ignore(source_data, args.include_saves)
    kept = [Path(current) / name for current, _, names in os.walk(source_data)
            for name in set(names) - set(skip(current, names))]
    source = (len(kept), sum(path.stat().st_size for path in kept))
    if packaged != source:
        fail(f"packaged Data differs from {source_data}: {packaged} vs {source}")
    executable = package_dir / (BINARY_NAME + (".exe" if os.name == "nt" else ""))
    if not executable.is_file() or not os.access(executable, os.X_OK):
        fail(f"{executable} is missing or not executable")

    # 2. The packaged Data plays headlessly with nothing missing. The window
    # itself is not opened: the explorer drives the same engine and assets.
    command = [
        "cargo", "run", "--release", "-q", "-p", "wolf-tools",
        "--bin", "explore_game", "--",
        "--data-dir", package_dir / "Data",
        "--max-ticks", str(args.max_ticks),
    ]
    if run(command).returncode != 0:
        fail("smoke check failed: the packaged game does not boot cleanly")
    print(f"Smoke check passed ({args.max_ticks} ticks, 0 missing assets)")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--data", help="the Data folder of the game to package")
    parser.add_argument("--target", default="sample", choices=sorted(TARGETS),
                        help="a reference game in .targets/, when --data is not given")
    parser.add_argument("--out-dir", default="dist")
    parser.add_argument("--link", action="store_true",
                        help="symlink Data/ instead of copying it (not redistributable)")
    parser.add_argument("--soundfont", type=Path,
                        help="a .sf2 to bundle in addition to any beside the game")
    parser.add_argument("--max-ticks", type=int, default=30)
    parser.add_argument("--include-saves", action="store_true", default=release_files.asked(),
                        help=release_files.HELP)
    parser.add_argument("--no-smoke", action="store_true", help="skip the smoke check")
    package(parser.parse_args())


if __name__ == "__main__":
    main()
