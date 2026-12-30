"""
tools/release_files.py

What the Python packagers and crates/wolf-web/build.sh leave out of a packaged game: the save
files, unless --include-saves asks for them, and EasyWolf's own files and signing keys, always.

This is the rule of wolf-packer (`is_save_file` and `is_private_file` in
crates/wolf-packer/src/sanitize.rs); both are tested against
crates/wolf-packer/testdata/release_files.txt.

Usage (build.sh):
    python3 tools/release_files.py DATA_DIR STAGE_DIR [--include-saves]

prints the line that names the saves left out and, when DATA_DIR holds a file to leave out,
makes STAGE_DIR a Data folder of links without them; otherwise STAGE_DIR is not there.
"""

import argparse
import os
import shutil
import sys
from pathlib import Path

ENV_INCLUDE_SAVES = "EASYWOLF_PACK_INCLUDE_SAVES"
HELP = f"pack the save (.sav) files too, which are otherwise left out (env: {ENV_INCLUDE_SAVES})"

SAVE_EXTENSION = "sav"
OWN_NAMES = {
    "creator-signing.pem", "keys.toml", "easywolf-saves.txt", "easywolf-hud.txt",
    "easywolf-hud-report.txt",
}
OWN_ENDINGS = (".ewstate", ".ewbug.zip", ".ew-tmp")
SETTINGS_HEADER = b"# EasyWolf Player Settings"
# The saves an import replaced, and the earlier copies of saves a game wrote over.
BACKUP_FOLDERS = {"SavesBackup", "Save.backup"}
HISTORY_SUFFIX = ".easywolf-history"
MAX_KEY_FILE_BYTES = 64 * 1024
# As deep as wolf-packer looks.
MAX_DEPTH = 32


def asked(env=None):
    """Whether the environment asks for the saves, as it asks wolf-desktop."""
    value = (os.environ if env is None else env).get(ENV_INCLUDE_SAVES, "")
    return value.strip().lower() in {"1", "true", "on", "yes"}


def is_save_file(name):
    stem, _, extension = name.rpartition(".")
    return bool(stem) and extension.lower() == SAVE_EXTENSION


def is_private_file(relative, source):
    """Whether the file at `source`, `relative` (`/`-separated) in the release, is EasyWolf's own
    or a secret."""
    parts = relative.split("/")
    name = parts[-1].lower()
    if any(part in BACKUP_FOLDERS or part.endswith(HISTORY_SUFFIX)
           or part.startswith(".replaced-") for part in parts):
        return True
    if name in OWN_NAMES or name.endswith(OWN_ENDINGS):
        return True
    if name == "settings.ini":
        return _head(source, len(SETTINGS_HEADER), lambda head: head == SETTINGS_HEADER)
    stem, _, extension = name.rpartition(".")
    return bool(stem) and extension == "pem" and _head(
        source, MAX_KEY_FILE_BYTES, lambda head: b"PRIVATE KEY" in head)


def _head(source, length, test):
    try:
        with open(source, "rb") as file:
            return test(file.read(length))
    except OSError:
        return True  # a file that cannot be read could not be packed either


def left_out(relative, source, include_saves):
    """Whether a release goes without this file."""
    return is_private_file(relative, source) or (
        not include_saves and is_save_file(Path(source).name))


def ignore(folder, include_saves, prefix="Data"):
    """For `shutil.copytree(folder, ...)`: skips what a release goes without."""
    folder = Path(folder)

    def names_to_skip(directory, names):
        inside = Path(directory).relative_to(folder).as_posix()
        start = prefix if inside == "." else f"{prefix}/{inside}"
        return [
            name for name in names
            if (path := Path(directory) / name).is_file()
            and left_out(f"{start}/{name}", path, include_saves)
        ]

    return names_to_skip


def saves_in(folder, prefix="", skip=()):
    """The save files below `folder` as sorted (path in the release, file) pairs; `prefix` is
    the path of `folder` in the release, `skip` holds folders not to look into."""
    skipped = {Path(path).resolve() for path in skip}
    found = []

    def walk(current, start, depth):
        if depth > MAX_DEPTH:
            return
        try:
            entries = list(current.iterdir())
        except OSError:
            return
        for path in entries:
            relative = f"{start}/{path.name}" if start else path.name
            if path.is_dir():
                if path.name.lower() != "__macosx" and path.resolve() not in skipped:
                    walk(path, relative, depth + 1)
            elif path.is_file() and is_save_file(path.name) and not is_private_file(relative, path):
                found.append((relative, path))

    walk(Path(folder), prefix, 0)
    return sorted(found)


def left_out_line(paths):
    return f"Left out the save files (--include-saves packs them): {', '.join(paths)}"


def report(data_dir, include_saves):
    """Prints wolf-desktop's line about the saves of the game whose Data folder is `data_dir`,
    for a build that takes only what is inside it (Android, web)."""
    data_dir = Path(data_dir).resolve()
    # Only a folder called Data has a game folder around it to look into.
    if data_dir.name.lower() == "data":
        found = saves_in(data_dir.parent)
        inside = data_dir.name + "/"
    else:
        found = saves_in(data_dir, "Data")
        inside = "Data/"
    if not include_saves:
        if found:
            print(left_out_line([path for path, _ in found]), flush=True)
        return
    outside = [path for path, _ in found if not path.startswith(inside)]
    if outside:
        print("Android and Web builds take only the save files inside Data, not: "
              + ", ".join(outside), flush=True)


def link_tree(source, destination, include_saves, copy=False):
    """Makes `destination` a copy of the Data folder `source` out of links to its files, without
    what a release goes without; out of copies with `copy`."""
    make = shutil.copy2 if copy else os.symlink
    source = Path(source).resolve()
    skip = ignore(source, include_saves)
    for current, folders, names in os.walk(source, followlinks=True):
        target = Path(destination) / Path(current).relative_to(source)
        target.mkdir(parents=True, exist_ok=True)
        skipped = set(skip(current, names))
        for name in names:
            if name in skipped:
                continue
            original = Path(current) / name
            try:
                make(original, target / name)
            except OSError:  # Windows without the right to make symbolic links
                shutil.copy2(original, target / name)


def holds_left_out(data_dir, include_saves):
    data_dir = Path(data_dir)
    skip = ignore(data_dir, include_saves)
    return any(skip(current, names) for current, _, names in os.walk(data_dir, followlinks=True))


def stage_data(data_dir, stage, include_saves):
    """Removes an earlier `stage`; makes it (`link_tree`) when `data_dir` holds something to
    leave out. Prints the line about the saves."""
    stage = Path(stage)
    if stage.exists():
        shutil.rmtree(stage)
    report(data_dir, include_saves)
    if holds_left_out(data_dir, include_saves):
        # Git Bash, which runs build.sh on Windows, cannot copy a folder of native links.
        link_tree(data_dir, stage, include_saves, copy=os.name == "nt")


def main(argv=None):
    parser = argparse.ArgumentParser(description="Stage a Data folder without saves and private files.")
    parser.add_argument("data", type=Path)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--include-saves", action="store_true", default=asked(), help=HELP)
    args = parser.parse_args(argv)
    stage_data(args.data, args.stage, args.include_saves)
    return 0


if __name__ == "__main__":
    sys.exit(main())
