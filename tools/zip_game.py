#!/usr/bin/env python3
"""
tools/zip_game.py

Packs a WOLF game's `Data` folder into a ZIP archive with `Data/` at its root,
for trying the web client's streaming (`?stream=game.zip`, served by
`tools/range_server.py`). The archive is left alone when it was packed from the
same folder and is newer than every file it would hold.

A `*.wolf` archive in the folder is packed as the file it is, stored as it
comes (it is packed already). The web client fetches it whole and reads the
games' files from it in memory, as it does for a dropped game. Nothing is
opened or written out of it here.

Usage:
    python3 tools/zip_game.py DATA_DIR OUT.zip
"""

import os
import sys
import zipfile


def data_files(data_dir):
    """Every file under `data_dir`, sorted, as (path on disk, name in the archive)."""
    found = []
    for folder, _, names in os.walk(data_dir, followlinks=True):
        for name in names:
            path = os.path.join(folder, name)
            relative = os.path.relpath(path, data_dir).replace(os.sep, "/")
            found.append((path, "Data/" + relative))
    return sorted(found, key=lambda item: item[1])


def is_wolf_archive(path):
    return path.lower().endswith(".wolf")


def source_of(data_dir):
    """What the archive's comment says it was packed from."""
    return os.path.realpath(data_dir).encode()


def is_current(data_dir, files, out):
    """Whether `out` was packed from `data_dir` and no file is newer than it."""
    if not os.path.exists(out):
        return False
    try:
        with zipfile.ZipFile(out) as archive:
            if archive.comment != source_of(data_dir):
                return False
    except zipfile.BadZipFile:
        return False
    built = os.path.getmtime(out)
    return all(os.path.getmtime(path) <= built for path, _ in files)


def pack(data_dir, out):
    """Writes `out` from `data_dir`; returns how many files it holds, or None
    when the archive was up to date."""
    files = data_files(data_dir)
    if not files:
        raise SystemExit(f"{data_dir}: no files to pack")
    if is_current(data_dir, files, out):
        return None
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    partial = out + ".partial"
    with zipfile.ZipFile(partial, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.comment = source_of(data_dir)
        for path, name in files:
            kind = zipfile.ZIP_STORED if is_wolf_archive(path) else zipfile.ZIP_DEFLATED
            archive.write(path, name, compress_type=kind)
    os.replace(partial, out)
    return len(files)


def main(argv):
    if len(argv) != 3:
        raise SystemExit(__doc__.strip())
    count = pack(argv[1], argv[2])
    print(f"{argv[2]} is up to date" if count is None else f"packed {count} files into {argv[2]}")


if __name__ == "__main__":
    main(sys.argv)
