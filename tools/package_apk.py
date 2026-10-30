#!/usr/bin/env python3
"""
tools/package_apk.py

Packages a WOLF RPG Editor game into a standalone Android APK:
    dist/android/<name>.apk

Inside the APK:
    lib/arm64-v8a/libmain.so    native rust engine build of crates/wolf-android
    assets/Data/                the game's Data folder (read via AAssetManager)
    assets/soundfont.sf2        SoundFont for MIDI music, when present

The APK takes the game's own identity, all from the game's files:
    name        the title in the game's Game.dat (else the game's folder name, else "EasyWolf")
    icon        the icon of the Game.exe beside the Data folder, scaled crisp into the adaptive
                icon layers; a game that kept the runtime's stock icon, or whose icon cannot
                be read, gets the generic EASYWolf icon
    package id  com.easywolf.game.<folder name>_<6 hex digits of the SHA-256 of the name>:
                stable across rebuilds (an update installs over the old build), different
                per game (two games installed side by side)

`--blank` builds the app with no game: "EasyWolf", the generic icon and the id
com.easywolf.engine. It lists the games in /sdcard/EasyWolf/Games and plays the chosen one.
The generic icon is a placeholder drawn by tools/make_android_icon.py; a designed icon is to
replace it (PNGs of the same names in crates/wolf-android/res/).

For the build the script rewrites crates/wolf-android/res/ (the name, the icon PNGs), the
`package` line of crates/wolf-android/Cargo.toml and the staged assets/ folder, and puts every
one back afterwards, also after an error or Ctrl-C: the working tree is clean after any run.

Then smoke-checks the APK: verifies native library, manifest, asset file tree count against
the source Data/ directory and, with the SDK's aapt, the package id, name and icon.

Usage:
    python3 tools/package_apk.py --data path/to/Game/Data [--out-dir dist/android]
        [--soundfont FILE] [--no-smoke] [--dev]
    python3 tools/package_apk.py --blank [--out-dir dist/android]
"""

import argparse
import hashlib
import os
import re
import shutil
import signal
import subprocess
import sys
import zipfile
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import make_android_icon  # noqa: E402
import pe_icon  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
TARGETS_DIR = ROOT / ".targets"
ANDROID_CRATE_DIR = ROOT / "crates" / "wolf-android"
STAGING_ASSETS_DIR = ANDROID_CRATE_DIR / "assets"
RES_DIR = make_android_icon.RES_DIR
STRINGS_XML = RES_DIR / "values" / "strings.xml"
CARGO_TOML = ANDROID_CRATE_DIR / "Cargo.toml"

# The blank app's identity (the committed res/ and Cargo.toml).
BLANK_LABEL = "EasyWolf"
BLANK_PACKAGE = "com.easywolf.engine"
BLANK_APK = "easywolf.apk"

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


def smoke_check(apk_path, expected_count, soundfonts, midi_count=0, blank=False):
    """Verifies APK contents: native so, manifest, and asset tree parity. The blank app has no
    assets to compare."""
    with zipfile.ZipFile(apk_path, "r") as zf:
        namelist = set(zf.namelist())

        if "lib/arm64-v8a/libmain.so" not in namelist:
            fail(f"{apk_path}: missing native library lib/arm64-v8a/libmain.so")
        if "AndroidManifest.xml" not in namelist:
            fail(f"{apk_path}: missing AndroidManifest.xml")
        if blank:
            print("Smoke check passed: valid APK container, native library and manifest present")
            return

        # Check assets/Data
        asset_prefix = "assets/Data/"
        asset_files = [name for name in namelist if name.startswith(asset_prefix) and not name.endswith("/")]

        if len(asset_files) != expected_count:
            fail(f"asset count mismatch in APK: {len(asset_files)} vs expected {expected_count}")

        if (soundfonts or midi_count) and "assets/soundfont.sf2" not in namelist:
            fail(f"{apk_path}: expected assets/soundfont.sf2 was not packaged")

    print(f"Smoke check passed: valid APK container, {len(asset_files)} asset files verified")


# --- the app's identity: name, package id, icon -------------------------------------------------


def normalize_title(text):
    """One line: runs of ASCII whitespace and control characters become one space, trimmed."""
    return re.sub(r"[\x00-\x20\x7f]+", " ", text).strip()


def resolve_label(title, folder_name):
    """(label, where it came from): the game's title, else the game's folder name, else the
    blank app's name."""
    for text, source in ((title, "Game.dat"), (folder_name, "folder name")):
        label = normalize_title(text or "")
        if label:
            return label, source
    return BLANK_LABEL, "default"


def android_string(text):
    """`text` as the content of an Android string resource: one line, XML-escaped, with the
    characters aapt reads as syntax (backslash, quotes, a leading `@` or `?`) escaped."""
    text = normalize_title(text)
    text = text.replace("\\", "\\\\").replace("'", "\\'").replace('"', '\\"')
    text = text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    return "\\" + text if text[:1] in ("@", "?") else text


def strings_xml(label):
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<resources>\n"
        f'    <string name="app_name">{android_string(label)}</string>\n'
        "</resources>\n"
    )


def package_slug(folder_name):
    """The folder name as a Java package segment: lower-case ASCII letters and digits, every
    other run of characters one `_`, trimmed, `g` in front of a start that is not a letter,
    at most 24 characters, `game` for nothing."""
    slug = re.sub(r"[^a-z0-9]+", "_", (folder_name or "").lower()).strip("_")
    if slug and not slug[0].isalpha():
        slug = "g" + slug
    return slug[:24].rstrip("_") or "game"


def package_id(folder_name, label):
    """`com.easywolf.game.<slug>_<hash6>`; `hash6` is the first six hex digits of the SHA-256
    of the label (UTF-8), so the id is the same on every build of a game, differs between
    games and carries no title."""
    digest = hashlib.sha256(label.encode("utf-8")).hexdigest()[:6]
    return f"com.easywolf.game.{package_slug(folder_name)}_{digest}"


def set_package_id(cargo_text, package):
    """`cargo_text` with the `package = "..."` line of `[package.metadata.android]` set."""
    lines = cargo_text.splitlines(keepends=True)
    in_section = False
    for at, line in enumerate(lines):
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = stripped == "[package.metadata.android]"
        elif in_section and re.match(r"package\s*=", stripped):
            lines[at] = re.sub(
                r'^(\s*package\s*=\s*)"[^"]*"',
                lambda match: f'{match.group(1)}"{package}"',
                line,
                count=1,
            )
            return "".join(lines)
    raise ValueError("no `package` line in [package.metadata.android]")


def read_game_title(data_dir):
    """The title of the game in `data_dir`, read by the engine from its Game.dat
    (`cargo run -p wolf-host --example game_title`) as UTF-8; None when it cannot be read."""
    command = ["cargo", "run", "-q", "-p", "wolf-host", "--example", "game_title", "--", str(data_dir)]
    print("+ " + " ".join(command[:7]) + " ...", flush=True)
    try:
        result = subprocess.run(command, cwd=ROOT, capture_output=True)
    except OSError as error:
        print(f"  title not read: {error}")
        return None
    if result.returncode != 0:
        note = result.stderr.decode("utf-8", "replace").strip().splitlines()
        print(f"  title not read: {note[-1] if note else 'no answer'}")
        return None
    try:
        return result.stdout.decode("utf-8").strip() or None
    except UnicodeDecodeError:
        print("  title not read: the answer is not UTF-8")
        return None


@dataclass
class Identity:
    """What the APK is called, how it is told from other apps and what its icon is."""

    label: str
    label_source: str
    package: str
    icon_kind: str
    icon_detail: str
    icon_files: dict = None  # res/-relative path -> PNG bytes, when the game's own icon is used


def find_game_exe(game_dir):
    """The `Game.exe` in `game_dir`, in any letter case; None without one."""
    if game_dir is None or not game_dir.is_dir():
        return None
    return next(
        (path for path in sorted(game_dir.iterdir())
         if path.is_file() and path.name.lower() == "game.exe"),
        None,
    )


def game_identity(name, game_dir, data_dir, read_title=read_game_title, load_icon=pe_icon.load_icon):
    """The identity of the APK packaged with the game in `data_dir` (its folder is `game_dir`,
    its name `name`)."""
    label, source = resolve_label(read_title(data_dir), name)
    found = load_icon(find_game_exe(game_dir))
    if found.kind == pe_icon.CUSTOM:
        icon_files = make_android_icon.game_files(found.image)
        detail = found.detail
    else:
        icon_files = None
        detail = f"generic EASYWolf icon ({found.detail})"
    return Identity(label, source, package_id(name, label), found.kind, detail, icon_files)


def blank_identity():
    return Identity(BLANK_LABEL, "default", BLANK_PACKAGE, "generic", "generic EASYWolf icon (blank app)")


class BuildFiles:
    """Every file the build changes goes through `write`, which keeps its original bytes (or
    that it did not exist). Leaving the `with` block, normally or by an error or Ctrl-C, puts
    them all back, removes the files that were created and the staged assets folder."""

    def __init__(self, staging=STAGING_ASSETS_DIR, root=ANDROID_CRATE_DIR):
        self.staging = staging
        self.root = root
        self.originals = {}

    def write(self, path, content):
        path = Path(path)
        if path not in self.originals:
            self.originals[path] = path.read_bytes() if path.is_file() else None
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

    def clear_staging(self):
        if self.staging.exists():
            shutil.rmtree(self.staging)

    def restore(self):
        for path, original in reversed(list(self.originals.items())):
            try:
                if original is not None:
                    path.write_bytes(original)
                    continue
                path.unlink(missing_ok=True)
                parent = path.parent
                while parent != self.root and parent.is_dir() and not any(parent.iterdir()):
                    parent.rmdir()
                    parent = parent.parent
            except OSError as error:
                print(f"warning: could not restore {path}: {error}", file=sys.stderr)
        self.originals.clear()
        self.clear_staging()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.restore()
        return False


def write_identity(build, identity):
    """Puts the identity into the files cargo-apk builds from. The blank app's are the
    committed ones, left as they are."""
    if identity.package != BLANK_PACKAGE:
        manifest = CARGO_TOML.read_bytes().decode("utf-8")
        build.write(CARGO_TOML, set_package_id(manifest, identity.package).encode("utf-8"))
    if identity.label != BLANK_LABEL:
        build.write(STRINGS_XML, strings_xml(identity.label).encode("utf-8"))
    for relative, content in (identity.icon_files or {}).items():
        build.write(RES_DIR / relative, content)


# --- the APK's manifest, read back with aapt ------------------------------------------------------


def find_aapt(env):
    """The `aapt` of the SDK's newest build-tools, else one on PATH; None when there is none."""
    for key in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        root = env.get(key)
        if root:
            tools = sorted((Path(root) / "build-tools").glob("*/aapt"))
            if tools:
                return tools[-1]
    found = shutil.which("aapt", path=env.get("PATH"))
    return Path(found) if found else None


def parse_badging(text):
    """What `aapt dump badging` says about the app: package, label, icon, launchable activity."""
    def first(pattern):
        match = re.search(pattern, text, re.MULTILINE)
        return match.group(1) if match else None

    return {
        "package": first(r"^package: name='([^']*)'"),
        "label": first(r"^application-label:'(.*)'$"),
        "icon": first(r"^application: .*\bicon='([^']*)'"),
        "icons": re.findall(r"^application-icon-\d+:'([^']*)'", text, re.MULTILINE),
        "launchable": first(r"^(launchable-activity: .*)$"),
    }


def check_identity(badging, identity):
    """The ways the manifest `badging` (from `parse_badging`) differs from `identity`."""
    wrong = []
    if badging["package"] != identity.package:
        wrong.append(f"package {badging['package']!r}, expected {identity.package!r}")
    if badging["label"] != normalize_title(identity.label):
        wrong.append(f"application label {badging['label']!r}, expected {normalize_title(identity.label)!r}")
    if not badging["icon"] or "ic_launcher" not in badging["icon"]:
        wrong.append(f"application icon {badging['icon']!r}, expected the ic_launcher resource")
    if not badging["launchable"]:
        wrong.append("no launchable activity")
    return wrong


def smoke_check_identity(apk_path, identity, env):
    """Asserts with aapt that the APK's package, label and icon are the ones written for it.
    Skipped, with a note, when the SDK has no aapt."""
    aapt = find_aapt(env)
    if aapt is None:
        print("Smoke check: aapt not found; package id, label and icon not checked")
        return
    result = subprocess.run(
        [str(aapt), "dump", "badging", str(apk_path)], capture_output=True, text=True, encoding="utf-8"
    )
    if result.returncode != 0:
        print(f"Smoke check: aapt could not read the APK ({result.stderr.strip()}); identity not checked")
        return
    badging = parse_badging(result.stdout)
    wrong = check_identity(badging, identity)
    if wrong:
        fail(f"{apk_path}: " + "; ".join(wrong))
    print(
        f"Smoke check passed: package {badging['package']}, label {badging['label']!r}, "
        f"icon {badging['icon']}"
    )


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
    blank = args.blank
    if blank:
        if args.data or args.soundfont:
            fail("--blank packages no game: it takes neither --data nor --soundfont")
        name, game_dir, data_dir = "easywolf", None, None
    else:
        name, game_dir, data_dir = resolve_game(args)
    if args.soundfont and not args.soundfont.is_file():
        fail(f"SoundFont {args.soundfont} not found")

    env = setup_android_env()
    soundfonts = [] if blank else find_soundfonts(game_dir, args.soundfont)

    out_dir = Path(args.out_dir)
    if not out_dir.is_absolute():
        out_dir = ROOT / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    dest_apk = out_dir / (BLANK_APK if blank else f"{name}.apk")

    print("Packaging the blank Android app (no game)..." if blank else f"Packaging Android APK for '{name}'...")
    if not blank:
        print(f"  Source Data: {data_dir}")
    print(f"  Output APK:  {dest_apk}")

    identity = blank_identity() if blank else game_identity(name, game_dir, data_dir)
    print(f"  Name:        {identity.label} ({identity.label_source})")
    print(f"  Package id:  {identity.package}")
    print(f"  Icon:        {identity.icon_detail}")

    staged_count = 0
    staged_size = 0
    midi_count = 0
    # Every file the build changes is put back when the block ends, also on an error or Ctrl-C.
    with BuildFiles() as build:
        build.clear_staging()  # nothing of an earlier run is packaged
        write_identity(build, identity)
        if blank:
            STAGING_ASSETS_DIR.mkdir(parents=True)  # cargo-apk wants the folder, empty here
        else:
            stage_assets(data_dir, soundfonts)
            staged_count, staged_size = tree_stats(STAGING_ASSETS_DIR / "Data")
            midi_count = count_midi(STAGING_ASSETS_DIR / "Data" / "BGM")
        built_apk = build_apk(release=not args.dev, env=env)
        shutil.copy2(built_apk, dest_apk)

    apk_size_mb = dest_apk.stat().st_size / (1024 * 1024)
    print(f"Packaged {name}: {dest_apk} ({apk_size_mb:.1f} MB)")
    if not blank:
        print(f"  Assets:     {staged_count} files, {staged_size / 1e6:.1f} MB")
        print(f"  SoundFonts: {', '.join(s.name for s in soundfonts) or 'none'}")

    if not args.no_smoke:
        smoke_check(dest_apk, staged_count, soundfonts, midi_count, blank)
        smoke_check_identity(dest_apk, identity, env)
    print(f"OK: {dest_apk}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--data", help="the Data folder of the game to package")
    parser.add_argument("--target", default="sample", choices=sorted(TARGETS),
                        help="a reference game in .targets/, when --data is not given")
    parser.add_argument("--blank", action="store_true",
                        help="package no game: the blank app that lists the games on the device")
    parser.add_argument("--out-dir", default="dist/android")
    parser.add_argument("--soundfont", type=Path,
                        help="a .sf2 to bundle in addition to any beside the game")
    parser.add_argument("--dev", action="store_true", help="build debug APK instead of release")
    parser.add_argument("--no-smoke", action="store_true", help="skip post-build smoke check")
    args = parser.parse_args()
    # A termination signal ends the run through the same cleanup as Ctrl-C.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    package_apk(args)


if __name__ == "__main__":
    main()
