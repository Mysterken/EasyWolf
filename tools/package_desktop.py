#!/usr/bin/env python3
"""
tools/package_desktop.py

Packages a WOLF RPG Editor game as a Windows desktop release that looks like the original
distribution:

    dist/desktop/<Game title>/
        Game.exe      the engine (release build of crates/wolf-desktop): graphical subsystem,
                      SoundFont inside, and the game's own icon in its resources
        Game.ini      copied from the game (else a default one)
        Data/         the game's data, or the Data.wolf / SE.wolf archives it ships
        Readme.txt .. the documents beside the game's Game.exe (.txt, .html, .htm, .md)

Nothing else goes in: no batch files, no logs, no debug files. The folder is the game's: a
player double-clicks Game.exe.

What it takes from the game:
    folder      GAME is the game's folder (the one that holds Data/ or Data.wolf and Game.exe),
                or its Data folder (the folder above it is then the game's)
    title       the title in Game.dat, as the engine reads it; else the game's folder name
                (Game.ini holds no title). It names the output folder, made safe for file
                systems.
    icon        the icon of the Game.exe beside Data, written out as an .ico file and linked
                into the new Game.exe; no Game.exe, a stock or unreadable icon: the generic
                EASYWolf icon

The cross-build is tools/build_windows.py's (rust-lld and the MSVC libraries of the Windows
drive, llvm-rc for the icon); see there for what it needs.

Usage:
    python3 tools/package_desktop.py --game PATH [--out-dir dist/desktop] [--target-dir DIR]
"""

import argparse
import re
import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import build_windows  # noqa: E402
import package_apk  # noqa: E402
import pe_icon  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent

# Documents copied from the game's folder, by extension.
DOC_EXTENSIONS = {".txt", ".html", ".htm", ".md"}
# Files that look like documents but are what a test run leaves behind (Log.txt in a game
# folder), by name without extension, lower case.
NOT_DOCS = {"log", "logs", "debug", "crash", "error", "errors", "output", "trace"}
# Left out of a copied Data folder.
JUNK_NAMES = {".ds_store", "thumbs.db", "desktop.ini"}
# Nothing of these may be in the release folder's top level.
FORBIDDEN_EXTENSIONS = {".bat", ".cmd", ".ps1", ".sh", ".log", ".csv", ".pdb"}

# Game.ini of a game that has none: the keys of the engine's own default.
DEFAULT_GAME_INI = """[DEFAULT]
Start=0
SoftModeFlag=0
WindowModeFlag=1
SEandBGM=3
FrameSkip=0
Proxy=
ProxyPort=
ScreenShotFlag=1
F12_Reset=1
Display_Number=0
Old_DirectX_Use=0
"""


def fail(message):
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)


def child(folder, name):
    """The entry of `folder` called `name` in any letter case; None without one."""
    if folder is None or not folder.is_dir():
        return None
    return next((path for path in sorted(folder.iterdir()) if path.name.lower() == name.lower()), None)


def resolve_game(path):
    """(game folder, Data folder or None) for `path`: the game's folder, or its Data folder."""
    folder = Path(path).resolve()
    if not folder.is_dir():
        raise ValueError(f"{folder} is not a folder")
    data = child(folder, "Data")
    archives = [p for p in folder.iterdir() if p.is_file() and p.suffix.lower() == ".wolf"]
    if (data is not None and data.is_dir()) or archives:
        return folder, data if data is not None and data.is_dir() else None
    if folder.name.lower() == "data" or child(folder, "Game.dat") is not None:
        return folder.parent, folder
    raise ValueError(f"{folder} is not a game folder (no Data folder and no .wolf archive in it)")


def safe_folder_name(title, fallback):
    """`title` as a folder name any file system takes: forbidden characters and runs of
    whitespace become one space, trailing dots and spaces go; `fallback` when nothing is left."""
    name = re.sub(r'[\x00-\x1f\x7f<>:"/\\|?*\s]+', " ", title or "").strip(" .")
    if name.upper() in {"CON", "PRN", "AUX", "NUL"} or re.fullmatch(r"(COM|LPT)[1-9]", name.upper()):
        name = f"{name}_"
    return name[:120].rstrip(" .") or fallback


def is_doc(path):
    return (
        path.is_file()
        and path.suffix.lower() in DOC_EXTENSIONS
        and path.stem.lower() not in NOT_DOCS
    )


def ignore_junk(_directory, names):
    return [name for name in names if name.lower() in JUNK_NAMES]


def check_clean(release):
    """Raises ValueError when the top level of `release` holds a script, a log or a debug file."""
    bad = [
        path.name for path in release.iterdir()
        if path.is_file() and path.suffix.lower() in FORBIDDEN_EXTENSIONS
    ]
    if bad:
        raise ValueError("the release folder holds files that do not belong there: " + ", ".join(bad))


def assemble_release(game_dir, data_dir, release, exe):
    """Builds the release folder `release` from the game in `game_dir` (its Data folder is
    `data_dir`, or None for a game with archives only) and the engine executable `exe`.
    An earlier folder of the same name is replaced. Returns `release`."""
    release = Path(release)
    game_dir = Path(game_dir).resolve()
    if release.resolve() == game_dir or release.resolve() in game_dir.parents:
        raise ValueError(f"the release folder {release} would replace the game's own folder")
    if release.is_symlink() or release.is_file():
        release.unlink()
    elif release.exists():
        shutil.rmtree(release)
    release.mkdir(parents=True)

    shutil.copy2(exe, release / "Game.exe")

    ini = child(game_dir, "Game.ini")
    if ini is not None and ini.is_file():
        shutil.copy2(ini, release / "Game.ini")
    else:
        (release / "Game.ini").write_bytes(DEFAULT_GAME_INI.replace("\n", "\r\n").encode("ascii"))

    if data_dir is not None:
        shutil.copytree(data_dir, release / "Data", ignore=ignore_junk)
    for archive in sorted(game_dir.iterdir()):
        if archive.is_file() and archive.suffix.lower() == ".wolf":
            shutil.copy2(archive, release / archive.name)

    for doc in sorted(game_dir.iterdir()):
        if is_doc(doc):
            shutil.copy2(doc, release / doc.name)

    check_clean(release)
    return release


def read_title(game_dir, data_dir):
    """The title of the game, from its Game.dat; None when it cannot be read."""
    return package_apk.read_game_title(data_dir if data_dir is not None else game_dir)


def package(game, out_dir, target_dir, build=build_windows.cross_build, title_of=read_title):
    """Packages the game at `game`; returns the release folder."""
    game_dir, data_dir = resolve_game(game)
    title = package_apk.normalize_title(title_of(game_dir, data_dir) or "")
    name = safe_folder_name(title, safe_folder_name(game_dir.name, "Game"))
    print(f"Game:        {game_dir}")
    print(f"Title:       {name} ({'Game.dat' if title else 'folder name'})")

    with tempfile.TemporaryDirectory(prefix="easywolf-icon-") as work:
        ico = Path(work) / "game.ico"
        found = pe_icon.save_ico(package_apk.find_game_exe(game_dir), ico)
        if found.kind == pe_icon.CUSTOM:
            print(f"Icon:        {found.detail}")
        else:
            print(f"Icon:        generic EASYWolf icon ({found.detail})")
        exe = build(target_dir, icon=ico)

    release = assemble_release(game_dir, data_dir, Path(out_dir) / name, exe)
    print(f"\nRelease: {release}")
    for entry in sorted(release.iterdir()):
        size = "" if entry.is_dir() else f"  ({entry.stat().st_size} bytes)"
        print(f"  {entry.name}{'/' if entry.is_dir() else ''}{size}")
    return release


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--game", required=True, type=Path, help="the game's folder (or its Data folder)")
    parser.add_argument("--out-dir", type=Path, default=Path("dist") / "desktop")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target" / "windows")
    args = parser.parse_args(argv)
    out_dir = args.out_dir if args.out_dir.is_absolute() else ROOT / args.out_dir
    if not str(args.game):
        print("error: no game given (the recipe takes GAME, or EASYWOLF_DATA_DIR)", file=sys.stderr)
        return 1
    try:
        package(args.game, out_dir, args.target_dir)
    except (ValueError, build_windows.BuildError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
