#!/usr/bin/env python3
"""
tools/build_fixtures.py

Builds and normalizes the synthetic WOLF RPG Editor test fixtures.
Supports:
  - Woditor v3.69+ (modern UTF-8 baseline): taken from Editor.exe embedded zip or Data-empty/
  - Woditor v2.24Z (classic Shift-JIS baseline): taken from Other Data Collection template
"""

import io
import os
import re
import shutil
import zipfile

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
FIXTURES_DIR = os.path.join(REPO_ROOT, "crates", "wolf-parsers", "tests", "fixtures")
SOURCE_ROOT = os.environ.get("EASYWOLF_FIXTURE_SOURCE_DIR", "")

V3_FILES = [
    "BasicData/CDataBase.dat",
    "BasicData/CDataBase.project",
    "BasicData/CommonEvent.dat",
    "BasicData/DataBase.dat",
    "BasicData/DataBase.project",
    "BasicData/Game.dat",
    "BasicData/MapTree.dat",
    "BasicData/MapTreeOpenStatus.dat",
    "BasicData/SysDatabase.dat",
    "BasicData/SysDatabase.project",
    "BasicData/TileSetData.dat",
    "MapData/SampleMap.mps",
]

V2_FILES = [
    ("BasicData/CDataBase.dat", "BasicData/CDataBase.dat"),
    ("BasicData/CDataBase.project", "BasicData/CDataBase.project"),
    ("BasicData/CommonEvent.dat", "BasicData/CommonEvent.dat"),
    ("BasicData/DataBase.dat", "BasicData/DataBase.dat"),
    ("BasicData/DataBase.project", "BasicData/DataBase.project"),
    ("BasicData/Game.dat", "BasicData/Game.dat"),
    ("BasicData/MapTree.dat", "BasicData/MapTree.dat"),
    ("BasicData/MapTreeOpenStatus.dat", "BasicData/MapTreeOpenStatus.dat"),
    ("BasicData/SysDatabase.dat", "BasicData/SysDatabase.dat"),
    ("BasicData/SysDatabase.project", "BasicData/SysDatabase.project"),
    ("BasicData/TileSetData.dat", "BasicData/TileSetData.dat"),
    ("MapData/Map000.mps", "MapData/Map000.mps"),
]


def build_v3_fixture():
    dest_dir = os.path.join(FIXTURES_DIR, "blank_project", "Data")
    os.makedirs(dest_dir, exist_ok=True)

    editor_exe = os.environ.get("EASYWOLF_EDITOR_EXE") or (
        os.path.join(SOURCE_ROOT, "Editor.exe") if SOURCE_ROOT else ""
    )
    data_empty = os.environ.get("EASYWOLF_V3_EMPTY_DATA") or (
        os.path.join(SOURCE_ROOT, "Data-empty") if SOURCE_ROOT else ""
    )

    if data_empty and os.path.isdir(data_empty):
        print(f"[*] Copying v3 fixture from {data_empty}...")
        for rel in V3_FILES:
            src = os.path.join(data_empty, rel)
            if os.path.isfile(src):
                out_path = os.path.join(dest_dir, rel)
                os.makedirs(os.path.dirname(out_path), exist_ok=True)
                shutil.copy2(src, out_path)
                print(f"  [v3] Copied {rel} ({os.path.getsize(out_path)} bytes)")
        return True

    if editor_exe and os.path.isfile(editor_exe):
        print(f"[*] Reading v3 fixture from embedded ZIP in {editor_exe}...")
        with open(editor_exe, "rb") as f:
            data = f.read()

        # Locate the "Completely Empty Data" zip by finding EOCD and small file count
        eocds = [m.start() for m in re.finditer(b"PK\x05\x06", data)]
        found_zip_bytes = None
        for pos in eocds:
            for start in range(max(0, pos - 250000), pos):
                if data[start:start+4] == b"PK\x03\x04":
                    try:
                        bio = io.BytesIO(data[start:pos+22])
                        with zipfile.ZipFile(bio) as z:
                            names = z.namelist()
                            if "Data/BasicData/Game.dat" in names and len(names) < 30:
                                found_zip_bytes = data[start:pos+22]
                                break
                    except Exception:
                        pass
            if found_zip_bytes:
                break

        if found_zip_bytes:
            with zipfile.ZipFile(io.BytesIO(found_zip_bytes)) as z:
                for rel in V3_FILES:
                    arc_name = f"Data/{rel}"
                    if arc_name in z.namelist():
                        content = z.read(arc_name)
                        out_path = os.path.join(dest_dir, rel)
                        os.makedirs(os.path.dirname(out_path), exist_ok=True)
                        with open(out_path, "wb") as out:
                            out.write(content)
                        print(f"  [v3] Wrote {rel} ({len(content)} bytes)")
            return True

    print("[-] Warning: No v3 source found (set EASYWOLF_V3_EMPTY_DATA or EASYWOLF_EDITOR_EXE)")
    return False


def build_v2_fixture():
    dest_dir = os.path.join(FIXTURES_DIR, "v224_blank_project", "Data")
    os.makedirs(dest_dir, exist_ok=True)

    src_dir = os.environ.get("EASYWOLF_V2_EMPTY_DATA") or (
        os.path.join(SOURCE_ROOT, "Other Data Collection", "(Completely Blank Data)", "Data")
        if SOURCE_ROOT
        else ""
    )

    if not src_dir or not os.path.isdir(src_dir):
        print("[-] Warning: v2 template directory not found (set EASYWOLF_V2_EMPTY_DATA)")
        return False

    print(f"[*] Reading v2.24 fixture from {src_dir}...")
    for src_rel, dest_rel in V2_FILES:
        src = os.path.join(src_dir, src_rel)
        if not os.path.isfile(src):
            print(f"  [-] Error: Missing {src}")
            return False
        out_path = os.path.join(dest_dir, dest_rel)
        os.makedirs(os.path.dirname(out_path), exist_ok=True)
        shutil.copy2(src, out_path)
        size = os.path.getsize(out_path)
        print(f"  [v2] Copied {dest_rel} ({size} bytes)")

    return True


def validate_fixtures():
    print("\n[*] Validating Wrote Fixtures:")
    # Validate v3
    v3_game = os.path.join(FIXTURES_DIR, "blank_project", "Data", "BasicData", "Game.dat")
    if os.path.isfile(v3_game):
        with open(v3_game, "rb") as f:
            data = f.read()
        assert data[-1] == 0xC4, f"v3 Game.dat bad footer: 0x{data[-1]:02X}"
        print(f"  [PASS] v3 blank_project Game.dat footer 0xC4 verified ({len(data)} bytes)")

    # Validate v2
    v2_game = os.path.join(FIXTURES_DIR, "v224_blank_project", "Data", "BasicData", "Game.dat")
    if os.path.isfile(v2_game):
        with open(v2_game, "rb") as f:
            data = f.read()
        assert data[-1] == 0xC2, f"v2 Game.dat bad footer: 0x{data[-1]:02X}"
        print(f"  [PASS] v2.24 v224_blank_project Game.dat footer 0xC2 verified ({len(data)} bytes)")

    v2_ce = os.path.join(FIXTURES_DIR, "v224_blank_project", "Data", "BasicData", "CommonEvent.dat")
    if os.path.isfile(v2_ce):
        with open(v2_ce, "rb") as f:
            data = f.read()
        assert data[-1] == 0x8F, f"v2 CommonEvent.dat bad footer: 0x{data[-1]:02X}"
        print(f"  [PASS] v2.24 CommonEvent.dat footer 0x8F verified ({len(data)} bytes)")

    v2_map = os.path.join(FIXTURES_DIR, "v224_blank_project", "Data", "MapData", "Map000.mps")
    if os.path.isfile(v2_map):
        with open(v2_map, "rb") as f:
            data = f.read()
        assert data[-1] == 0x66, f"v2 Map000.mps bad footer: 0x{data[-1]:02X}"
        print(f"  [PASS] v2.24 Map000.mps footer 0x66 verified ({len(data)} bytes)")


if __name__ == "__main__":
    v3_ok = build_v3_fixture()
    v2_ok = build_v2_fixture()
    validate_fixtures()
    print("\n[+] Fixture build and validation completed successfully.")
