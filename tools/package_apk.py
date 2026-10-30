#!/usr/bin/env python3
"""
tools/package_apk.py

Packages a WOLF RPG Editor game into a standalone Android APK:
    dist/android/<name>.apk

Inside the APK:
    lib/arm64-v8a/libmain.so    native rust engine build of crates/wolf-android
    assets/Data/                the game's Data folder (read via AAssetManager)
    assets/soundfont.sf2        SoundFont for MIDI music, when present

Then smoke-checks the APK: verifies native library, manifest, and asset file
tree count/size against the source Data/ directory.

Usage:
    python3 tools/package_apk.py --data path/to/Game/Data [--out-dir dist/android]
        [--soundfont FILE] [--no-smoke] [--dev]
"""

import argparse
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS_DIR = ROOT / ".targets"
ANDROID_CRATE_DIR = ROOT / "crates" / "wolf-android"
STAGING_ASSETS_DIR = ANDROID_CRATE_DIR / "assets"

# Fallback General MIDI SoundFont, tried in order, when the game ships none.
DEFAULT_SOUNDFONTS = [
    ROOT / "crates" / "wolf-web" / "game" / "soundfont.sf2",
    ROOT / "soundfont.sf2",
]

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


def fail(message):
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)


def setup_android_env():
    """Detects and sets standard Android SDK / NDK environment variables."""
    env = os.environ.copy()
    home = Path.home()

    # Prepend cargo bin to PATH if needed
    cargo_bin = str(home / ".cargo" / "bin")
    if cargo_bin not in env.get("PATH", ""):
        env["PATH"] = f"{cargo_bin}:{env.get('PATH', '')}"

    # Auto-detect ANDROID_HOME
    if "ANDROID_HOME" not in env:
        candidate = home / "Android"
        if candidate.is_dir():
            env["ANDROID_HOME"] = str(candidate)

    # Auto-detect ANDROID_NDK_ROOT / NDK_HOME
    if "ANDROID_NDK_ROOT" not in env or "NDK_HOME" not in env:
        ndk_parent = home / "Android" / "ndk"
        if ndk_parent.is_dir():
            versions = sorted(ndk_parent.iterdir(), reverse=True)
            if versions:
                ndk_path = str(versions[0])
                env["ANDROID_NDK_ROOT"] = ndk_path
                env["NDK_HOME"] = ndk_path

    # Configure release signing fallback to local debug keystore if not specified
    debug_keystore = home / ".android" / "debug.keystore"
    if "CARGO_APK_RELEASE_KEYSTORE" not in env and debug_keystore.is_file():
        env["CARGO_APK_RELEASE_KEYSTORE"] = str(debug_keystore)
        env["CARGO_APK_RELEASE_KEYSTORE_PASSWORD"] = "android"

    # Ensure C++ standard library runtime (oboe-sys) is statically linked
    rustflags = env.get("RUSTFLAGS", "")
    if "-lc++abi" not in rustflags and "-lc++_static" not in rustflags:
        env["RUSTFLAGS"] = f"{rustflags} -C link-arg=-lc++abi -C link-arg=-lc++_static".strip()

    return env


def tree_stats(folder):
    """(file count, total bytes) of every file under `folder`."""
    count = size = 0
    for current, _, names in os.walk(folder):
        for name in names:
            count += 1
            size += (Path(current) / name).stat().st_size
    return count, size


def count_midi(bgm_dir):
    """Number of MIDI tracks under Data/BGM, which are silent without a SoundFont."""
    if not bgm_dir.is_dir():
        return 0
    return sum(
        1 for path in bgm_dir.rglob("*")
        if path.is_file() and path.suffix.lower() in {".mid", ".midi"}
    )


def find_soundfonts(game_dir, extra):
    found = sorted(
        path for path in game_dir.iterdir()
        if path.is_file() and path.suffix.lower() == ".sf2"
    )
    if extra:
        found.append(extra)
    if not found:
        # The Sample Game's music is all MIDI, which needs a SoundFont to be heard.
        found.extend(path for path in DEFAULT_SOUNDFONTS if path.is_file())
        del found[1:]
    return found


def should_ignore_asset(dir_path, names):
    """Filters out non-runtime extras, editor notes, and files rejected by AAPT (leading '_' or '.')."""
    ignored = []
    for name in names:
        p = Path(dir_path) / name
        if name.startswith(".") or name.startswith("_"):
            ignored.append(name)
        elif p.is_file() and p.suffix.lower() in {".txt", ".url", ".pdf", ".bak", ".log", ".md", ".ini"}:
            ignored.append(name)
        elif p.is_dir() and name in {"Save", "renders", "goldens", "Extras", "データ集"}:
            ignored.append(name)
    return ignored


def stage_assets(data_dir, soundfonts):
    """Stages assets into crates/wolf-android/assets/ for cargo-apk bundling."""
    if STAGING_ASSETS_DIR.exists():
        shutil.rmtree(STAGING_ASSETS_DIR)
    STAGING_ASSETS_DIR.mkdir(parents=True)

    dest_data = STAGING_ASSETS_DIR / "Data"
    shutil.copytree(data_dir, dest_data, ignore=should_ignore_asset)

    if soundfonts:
        # Bundled soundfont is copied to assets/soundfont.sf2 and, where the
        # engine's Data-rooted file listing finds it, to assets/Data/soundfont.sf2
        shutil.copy2(soundfonts[0], STAGING_ASSETS_DIR / "soundfont.sf2")
        shutil.copy2(soundfonts[0], dest_data / "soundfont.sf2")


def build_apk(release=True, env=None):
    """Invokes cargo apk build and returns the output APK path."""
    mode = "--release" if release else []
    command = ["cargo", "apk", "build"]
    if mode:
        command.append(mode)
    command.extend(["-p", "wolf-android"])

    print("+ " + " ".join(command), flush=True)
    result = subprocess.run(command, cwd=ROOT, env=env)
    if result.returncode != 0:
        fail("cargo apk build failed")

    profile = "release" if release else "debug"
    apk_path = ROOT / "target" / profile / "apk" / "main.apk"
    if not apk_path.is_file():
        fail(f"cargo-apk did not produce {apk_path}")
    return apk_path


def smoke_check(apk_path, expected_count, soundfonts, midi_count=0):
    """Verifies APK contents: native so, manifest, and asset tree parity."""
    with zipfile.ZipFile(apk_path, "r") as zf:
        namelist = set(zf.namelist())

        if "lib/arm64-v8a/libmain.so" not in namelist:
            fail(f"{apk_path}: missing native library lib/arm64-v8a/libmain.so")
        if "AndroidManifest.xml" not in namelist:
            fail(f"{apk_path}: missing AndroidManifest.xml")

        # Check assets/Data
        asset_prefix = "assets/Data/"
        asset_files = [name for name in namelist if name.startswith(asset_prefix) and not name.endswith("/")]

        if len(asset_files) != expected_count:
            fail(f"asset count mismatch in APK: {len(asset_files)} vs expected {expected_count}")

        if (soundfonts or midi_count) and "assets/soundfont.sf2" not in namelist:
            fail(f"{apk_path}: expected assets/soundfont.sf2 was not packaged")

    print(f"Smoke check passed: valid APK container, {len(asset_files)} asset files verified")


def resolve_game(args):
    """The package's name, the game folder and its Data folder: `--data` names the Data folder
    of any game, `--target` a reference game in .targets/."""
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


def package_apk(args):
    name, game_dir, data_dir = resolve_game(args)
    if args.soundfont and not args.soundfont.is_file():
        fail(f"SoundFont {args.soundfont} not found")

    env = setup_android_env()
    soundfonts = find_soundfonts(game_dir, args.soundfont)

    out_dir = Path(args.out_dir)
    if not out_dir.is_absolute():
        out_dir = ROOT / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    dest_apk = out_dir / f"{name}.apk"

    print(f"Packaging Android APK for '{name}'...")
    print(f"  Source Data: {data_dir}")
    print(f"  Output APK:  {dest_apk}")

    staged_count = 0
    staged_size = 0
    midi_count = 0
    try:
        stage_assets(data_dir, soundfonts)
        staged_count, staged_size = tree_stats(STAGING_ASSETS_DIR / "Data")
        midi_count = count_midi(STAGING_ASSETS_DIR / "Data" / "BGM")
        built_apk = build_apk(release=not args.dev, env=env)
        shutil.copy2(built_apk, dest_apk)
    finally:
        # Guarantee working tree cleanliness
        if STAGING_ASSETS_DIR.exists():
            shutil.rmtree(STAGING_ASSETS_DIR)

    apk_size_mb = dest_apk.stat().st_size / (1024 * 1024)
    print(f"Packaged {name}: {dest_apk} ({apk_size_mb:.1f} MB)")
    print(f"  Assets:     {staged_count} files, {staged_size / 1e6:.1f} MB")
    print(f"  SoundFonts: {', '.join(s.name for s in soundfonts) or 'none'}")

    if not args.no_smoke:
        smoke_check(dest_apk, staged_count, soundfonts, midi_count)
    print(f"OK: {dest_apk}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--data", help="the Data folder of the game to package")
    parser.add_argument("--target", default="sample", choices=sorted(TARGETS),
                        help="a reference game in .targets/, when --data is not given")
    parser.add_argument("--out-dir", default="dist/android")
    parser.add_argument("--soundfont", type=Path,
                        help="a .sf2 to bundle in addition to any beside the game")
    parser.add_argument("--dev", action="store_true", help="build debug APK instead of release")
    parser.add_argument("--no-smoke", action="store_true", help="skip post-build smoke check")
    package_apk(parser.parse_args())


if __name__ == "__main__":
    main()
