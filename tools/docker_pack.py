#!/usr/bin/env python3
"""
tools/docker_pack.py

The entry point of the packager image (ghcr.io/easywolf/easywolf-pack): packages the game in the
mounted folder for one target, with no Rust or Python on the host.

    docker run --rm -v "$(pwd)":/game ghcr.io/easywolf/easywolf-pack --target web --output dist/

    --target web      the browser client and its PWA shell (crates/wolf-web/build.sh)
    --target linux    a standalone Linux folder (tools/package_desktop.py --platform linux)
    --target android  an APK with the game inside (tools/package_apk.py)

The game is the mounted /game: the folder that holds Data/ (or the Data.wolf archive), or its
Data folder. --output is relative to it, so the result lands on the host beside the game; what is
written is handed to the owner of /game, not left to root.

Windows and macOS packages are not made here: the Windows build needs the MSVC libraries of a
Windows install, and a macOS bundle can only be built on a Mac (see tools/package_desktop.py).

Usage:
    python3 tools/docker_pack.py --target {web,linux,android} [--game /game] [--output dist/]
        [--soundfont FILE]
"""

import argparse
import os
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_GAME = Path("/game")
DEFAULT_OUTPUT = Path("dist")
TARGETS = ("web", "linux", "android")
NOT_HERE = {
    "windows": "a Windows package is built with tools/package_desktop.py on a machine with the MSVC libraries (see tools/build_windows.py)",
    "macos": "a macOS bundle can only be built on a Mac (tools/package_desktop.py --platform macos)",
}


class PackError(Exception):
    """The request cannot be carried out; the message says why."""


@dataclass(frozen=True)
class Plan:
    """What one target needs: commands to run (from the repository root) and, for the web client,
    the folder to copy out afterwards."""

    commands: tuple[tuple[str, ...], ...]
    copy_from: Path | None
    copy_to: Path | None
    result: Path


def game_data(game: Path) -> Path:
    """The Data folder of the game at `game`: its `Data/`, else `game` itself when it is the Data
    folder (or holds the Data.wolf archive)."""
    if not game.is_dir():
        raise PackError(f"no game folder at {game}: mount it with -v \"$(pwd)\":{DEFAULT_GAME}")
    if (game / "Data").is_dir():
        return game / "Data"
    if any(game.glob("*.wolf")) or any(game.glob("*.dat")) or any(game.glob("*/*.dat")):
        return game
    raise PackError(f"{game} holds no Data folder, Data.wolf or .dat files: is it a WOLF RPG game?")


def plan(target: str, game: Path, output: Path, soundfont: Path | None = None, root: Path = ROOT) -> Plan:
    """The steps for `target`. `output` is already absolute."""
    if target in NOT_HERE:
        raise PackError(f"--target {target}: {NOT_HERE[target]}")
    if target not in TARGETS:
        raise PackError(f"unknown target {target!r}; one of {', '.join(TARGETS)}")
    data = game_data(game)
    py = sys.executable or "python3"
    if target == "web":
        build = str(root / "crates" / "wolf-web" / "build.sh")
        return Plan(
            commands=(("sh", build, str(data)),),
            copy_from=root / "crates" / "wolf-web" / "dist",
            copy_to=output / "web",
            result=output / "web",
        )
    if target == "linux":
        out = output / "linux"
        return Plan(
            commands=((py, str(root / "tools" / "package_desktop.py"), "--game", str(game),
                       "--platform", "linux", "--out-dir", str(out)),),
            copy_from=None, copy_to=None, result=out,
        )
    out = output / "android"
    command = [py, str(root / "tools" / "package_apk.py"), "--data", str(data), "--out-dir", str(out)]
    if soundfont is not None:
        command += ["--soundfont", str(soundfont)]
    return Plan(commands=(tuple(command),), copy_from=None, copy_to=None, result=out)


def hand_over(path: Path, like: Path) -> None:
    """Gives `path` (a tree) to the owner of `like`, when this runs as root: the files of a
    container are root's, and the player cannot delete them from the host otherwise."""
    if not hasattr(os, "geteuid") or os.geteuid() != 0 or not path.exists():
        return
    st = like.stat()
    for entry in [path, *path.rglob("*")]:
        os.chown(entry, st.st_uid, st.st_gid, follow_symlinks=False)


def run(plan_: Plan, game: Path, root: Path = ROOT) -> None:
    for command in plan_.commands:
        print("+", " ".join(command), flush=True)
        subprocess.run(command, cwd=root, check=True)
    if plan_.copy_from is not None and plan_.copy_to is not None:
        if not plan_.copy_from.is_dir():
            raise PackError(f"the build left nothing at {plan_.copy_from}")
        if plan_.copy_to.exists():
            shutil.rmtree(plan_.copy_to)
        plan_.copy_to.parent.mkdir(parents=True, exist_ok=True)
        # The client's folder links the game and the build in place; the copy holds the files.
        shutil.copytree(plan_.copy_from, plan_.copy_to, symlinks=False)
    hand_over(plan_.result, game)
    print(f"OK: {plan_.result}")


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--target", required=True, choices=[*TARGETS, *NOT_HERE],
                        help="what to package the game as")
    parser.add_argument("--game", type=Path, default=DEFAULT_GAME,
                        help=f"the game's folder (default: {DEFAULT_GAME})")
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT,
                        help="where the package goes, relative to the game's folder (default: dist/)")
    parser.add_argument("--soundfont", type=Path, help="a .sf2 to bundle (android)")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    output = args.output if args.output.is_absolute() else args.game / args.output
    try:
        steps = plan(args.target, args.game, output, args.soundfont)
        run(steps, args.game)
    except PackError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    except subprocess.CalledProcessError as error:
        print(f"error: {' '.join(error.cmd[:2])} failed ({error.returncode})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
