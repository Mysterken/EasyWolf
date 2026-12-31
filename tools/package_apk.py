#!/usr/bin/env python3
"""
tools/package_apk.py

Packages a WOLF RPG Editor game into a standalone Android APK:
    dist/android/<name>.apk

Inside the APK:
    lib/arm64-v8a/libmain.so    native rust engine build of crates/wolf-android
    classes.dex                 the app's Java activity (crates/wolf-android/java/), which opens the
                                system's file picker; compiled here, cargo-apk does not do it
    assets/Data/                the game's Data folder (read via AAssetManager)
    assets/soundfont.sf2        SoundFont for MIDI music, when present

The APK takes the game's own identity, all from the game's files:
    name        the title in the game's Game.dat (else the game's folder name, else "EasyWolf")
    version     the version of the Game.exe (else GamePro.exe) beside the Data folder, which
                numbers the game's v3 saves, is packaged as assets/Data/easywolf-exe-version.txt
    icon        the icon of the Game.exe beside the Data folder, scaled crisp into the adaptive
                icon layers; a game that kept the runtime's stock icon, or whose icon cannot
                be read, gets the generic EasyWolf icon
    package id  com.easywolf.game.<folder name>_<6 hex digits of the SHA-256 of the name>:
                stable across rebuilds (an update installs over the old build), different
                per game (two games installed side by side)
    orientation sensorLandscape: the game stays in landscape (either way up)

`--blank` builds the app with no game: "EasyWolf", the generic icon and the id
com.easywolf.engine.restricted. It lists the games added through the system's file picker and plays the
chosen one. It carries the web client's SoundFont (microGM, crates/wolf-web/assets/) as
assets/soundfont.sf2, the music of the games that bring none. Its library follows the phone like any app; a game is in
landscape while auto-rotate is off and turns any way up while it is on (the manifest says fullUser;
the activity requests the rest). Its permissions are VIBRATE, INTERNET, POST_NOTIFICATIONS and WAKE_LOCK.
`--blank --storage` (or `--storage` alone) builds the same app as the storage flavour: crate feature
`all-files`, the extra permission MANAGE_EXTERNAL_STORAGE (All files access), the name "EasyWolf"
and the id com.easywolf.engine, so that it installs beside the default (restricted) build
(easywolf-restricted.apk), as easywolf.apk. A packaged game APK cannot be a storage build: --storage refuses --data and --target. The
default build never holds the permission, and the smoke check fails a default APK that has it and a
storage APK that lacks it.
The generic icon is a placeholder drawn by tools/make_android_icon.py; a designed icon is to
replace it (PNGs of the same names in crates/wolf-android/res/).

For the build the script rewrites crates/wolf-android/res/ (the name, the icon PNGs), the
`package` and `orientation` lines of crates/wolf-android/Cargo.toml (for `--storage`, one more
uses_permission entry too) and the staged assets/ folder, and puts every one back afterwards, also after an error or Ctrl-C: the working tree is clean after any run.

aapt refuses every file whose name has a non-ASCII character ("Invalid filename"). Those files
are left out of the staged assets and added to the built APK afterwards, under the same
assets/Data/... paths with UTF-8 names. The same step adds classes.dex (the JDK's javac with
--release 8, then the SDK's d8); the APK is then zip-aligned and signed again, once, with the
keystore the build used. The Java classes are top-level only: d8 crashes on an inner class
compiled by a recent JDK, so a class name with a `$` stops the build.

Then smoke-checks the APK: verifies native library, classes.dex, manifest, asset file tree count
against the source Data/ directory and, with the SDK's aapt, the package id, name, icon and
screen orientation, that our activity is the launchable one and the permissions: the four base ones,
or those and MANAGE_EXTERNAL_STORAGE for `--storage`.

Usage:
    python3 tools/package_apk.py --data path/to/Game/Data [--out-dir dist/android]
        [--soundfont FILE] [--no-smoke] [--dev]
    python3 tools/package_apk.py --blank [--out-dir dist/android]
    python3 tools/package_apk.py --blank --storage [--out-dir dist/android]
    python3 tools/package_apk.py --prebuilt --data path/to/Game/Data [--template APK_OR_DIR]
        [--wolf-desktop PATH] [--out-dir dist/android]

--prebuilt (or --template) repacks the released easywolf-android.apk instead of building one:
cargo-apk, aapt, zipalign and apksigner are not run, and neither is the Java build. The
repacking (manifest patch, assets, 4-byte alignment, signing) is handled by `wolf-desktop --pack`:
this script finds wolf-desktop (--wolf-desktop, the PATH, target/release/), checks the template
and runs it. --template is the APK, or a folder holding easywolf-android.apk; without it wolf-desktop
uses its template cache.
"""

import argparse
import hashlib
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import zipfile
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import compress_release  # noqa: E402
import make_android_icon  # noqa: E402
import pe_icon  # noqa: E402
import release_files  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
# The released Android template and the engine binary that repacks templates (--prebuilt).
APK_TEMPLATE_NAME = "easywolf-android.apk"
WOLF_DESKTOP_NAME = "wolf-desktop"
TARGETS_DIR = ROOT / ".targets"
ANDROID_CRATE_DIR = ROOT / "crates" / "wolf-android"
STAGING_ASSETS_DIR = ANDROID_CRATE_DIR / "assets"
RES_DIR = make_android_icon.RES_DIR
STRINGS_XML = RES_DIR / "values" / "strings.xml"
CARGO_TOML = ANDROID_CRATE_DIR / "Cargo.toml"
JAVA_DIR = ANDROID_CRATE_DIR / "java"

# The activity the manifest names (`[package.metadata.android.application.activity]`), and the
# permissions every build asks for (the storage build adds one).
ACTIVITY_CLASS = "com.easywolf.player.EasyWolfActivity"
PERMISSIONS = [
    "android.permission.VIBRATE",
    "android.permission.INTERNET",
    "android.permission.POST_NOTIFICATIONS",
    "android.permission.WAKE_LOCK",
]
# The platform the Java is compiled against when it is installed (`target_sdk_version`).
TARGET_SDK = 34

# The blank app's identity (the committed res/ and Cargo.toml).
BLANK_LABEL = "EasyWolf"
BLANK_PACKAGE = "com.easywolf.engine.restricted"
BLANK_APK = "easywolf-restricted.apk"
# The storage flavour of the blank app (`--storage`): All files access on top of VIBRATE, built with the
# crate feature that asks whether it is granted. Another id and name, so that it installs beside
# the default build.
STORAGE_LABEL = "EasyWolf"
STORAGE_PACKAGE = "com.easywolf.engine"
STORAGE_APK = "easywolf.apk"
STORAGE_PERMISSION = "android.permission.MANAGE_EXTERNAL_STORAGE"
STORAGE_FEATURE = "all-files"
# The activity's `orientation` in Cargo.toml: `fullUser` is the engine app's, whose activity asks
# for landscape while a game shows with auto-rotate off (RotationFollower.java); an APK packaged with one game stays in
# landscape. The committed manifest holds the blank app's, as it does its id.
BLANK_ORIENTATION = "fullUser"
GAME_ORIENTATION = "sensorLandscape"
# android:screenOrientation as aapt prints it (`ActivityInfo.SCREEN_ORIENTATION_*`).
ORIENTATION_NAMES = {0x6: "sensorLandscape", 0xA: "fullSensor", 0xD: "fullUser"}
# The activity's `launch_mode` and `always_retain_task_state` in Cargo.toml, kept in every APK:
# tapping the launcher icon while a game runs brings that task back instead of resetting it to the
# library. android:launchMode as aapt prints it (`ActivityInfo.LAUNCH_*`).
ACTIVITY_LAUNCH_MODE = "singleTask"
LAUNCH_MODE_NAMES = {0x0: "standard", 0x1: "singleTop", 0x2: "singleTask", 0x3: "singleInstance"}
ACTIVITY_SECTION = "[package.metadata.android.application.activity]"

# The SoundFont the blank app carries: microGM, the web client's (WTFPL 2.0, attribution in
# crates/wolf-web/assets/README.md). A tracked file, 2.6 MB.
BLANK_SOUNDFONT = ROOT / "crates" / "wolf-web" / "assets" / "soundfont.sf2"
# The most the blank APK may weigh: it is a download. 3.6 MB without the SoundFont, and the SoundFont adds at most its own 2.6 MB.
BLANK_APK_MAX_BYTES = 15 * 1024 * 1024

# Fallback General MIDI SoundFont of an APK packaged with a game, tried in order, when the game
# ships none.
DEFAULT_SOUNDFONTS = [
    ROOT / "crates" / "wolf-web" / "game" / "soundfont.sf2",
    ROOT / "soundfont.sf2",
]

# The reference game packaged when neither --data nor --target is given.
DEFAULT_TARGET = "sample"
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
        env["PATH"] = f"{cargo_bin}{os.pathsep}{env.get('PATH', '')}"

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

    # Ensure C++ standard library runtime (cpal's oboe-sys) is statically linked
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
        elif p.is_dir() and name in {"renders", "goldens", "Extras", "データ集"}:
            ignored.append(name)
    return ignored


def walk_assets(data_dir, include_saves=False):
    """The files of the Data folder the APK carries, as paths relative to it, sorted: every file
    under `data_dir` that `should_ignore_asset` lets through, without the save files (unless
    `include_saves`) and without EasyWolf's own files and keys."""
    data_dir = Path(data_dir)
    found = []
    for current, dirs, names in os.walk(data_dir):
        skipped = set(should_ignore_asset(current, dirs + names))
        dirs[:] = sorted(name for name in dirs if name not in skipped)
        found.extend(
            (Path(current) / name).relative_to(data_dir)
            for name in names if name not in skipped
            and not release_files.left_out(
                "Data/" + (Path(current) / name).relative_to(data_dir).as_posix(),
                Path(current) / name, include_saves)
        )
    return sorted(found)


def aapt_accepts(relative):
    """Whether aapt takes the file at `relative` (a path inside Data): it refuses any name with a
    non-ASCII character, in any locale."""
    return relative.as_posix().isascii()


# The engine's record of the game's build (`wolf_parsers::pe_version::EXE_VERSION_RECORD`).
EXE_VERSION_RECORD = "easywolf-exe-version.txt"

# The list of the game's files at the root of the assets (`wolf_host::ASSET_INDEX_FILE`): the app
# finds a file or a folder by a name that differs in case from the stored one through it.
ASSET_INDEX_FILE = "easywolf-asset-index.txt"


def version_record(game_dir, data_dir):
    """The bytes of the record of the game's build a package carries: a package has no
    `Game.exe` of the game's, and the game's saves are numbered by its version. It is the record
    the game has already (in `data_dir`, or beside the archives when there is no Data folder),
    else one made from `Game.exe`, else `GamePro.exe`, in `game_dir`. None when neither names a
    v3 build."""
    files = {}
    for folder in (game_dir, data_dir if data_dir is not None else game_dir):
        if folder is not None and Path(folder).is_dir():
            files[Path(folder)] = {
                path.name.lower(): path for path in sorted(Path(folder).iterdir(), reverse=True) if path.is_file()
            }
    held = files.get(Path(data_dir if data_dir is not None else game_dir), {})
    if EXE_VERSION_RECORD in held:
        return held[EXE_VERSION_RECORD].read_bytes()
    for name in ("game.exe", "gamepro.exe"):
        exe = files.get(Path(game_dir), {}).get(name)
        version = pe_icon.read_exe_version(exe.read_bytes()) if exe else None
        # The engine's own executable, in a release packed again, is no v3 build.
        if version and version[0] == 3:
            return f"{version[0]}.{version[1]}\n".encode("ascii")
    return None


def asset_index_text(paths, record, soundfonts):
    """The text of the asset index: the Data-relative POSIX paths in `paths` (the files of the
    game, those left out for aapt too), the version record when there is one, and the SoundFont
    staged in Data; sorted, one per line, without a final newline."""
    names = {Path(path).as_posix() for path in paths}
    if record is not None:
        names.add(EXE_VERSION_RECORD)
    if soundfonts:
        names.add("soundfont.sf2")
    return "\n".join(sorted(names))


def stage_assets(data_dir, soundfonts, record=None, include_saves=False):
    """Stages assets into crates/wolf-android/assets/ for cargo-apk bundling. The files aapt
    refuses (`aapt_accepts`) are not staged: the paths relative to Data of those left out are
    returned, for `inject_assets`. `record` (`version_record`) is staged in Data, where the
    filter of text files does not reach it. The index of every Data path, those left out
    included, is staged at the root of the assets (`ASSET_INDEX_FILE`)."""
    if STAGING_ASSETS_DIR.exists():
        shutil.rmtree(STAGING_ASSETS_DIR)
    STAGING_ASSETS_DIR.mkdir(parents=True)

    dest_data = STAGING_ASSETS_DIR / "Data"
    dest_data.mkdir()
    left_out = []
    game_files = walk_assets(data_dir, include_saves)
    for relative in game_files:
        if not aapt_accepts(relative):
            left_out.append(relative)
            continue
        target = dest_data / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(Path(data_dir) / relative, target)
    if record is not None:
        (dest_data / EXE_VERSION_RECORD).write_bytes(record)

    if soundfonts:
        # Bundled soundfont is copied to assets/soundfont.sf2 and, where the
        # engine's Data-rooted file listing finds it, to assets/Data/soundfont.sf2
        shutil.copy2(soundfonts[0], STAGING_ASSETS_DIR / "soundfont.sf2")
        shutil.copy2(soundfonts[0], dest_data / "soundfont.sf2")
    (STAGING_ASSETS_DIR / ASSET_INDEX_FILE).write_bytes(
        asset_index_text(game_files, record, soundfonts).encode("utf-8")
    )
    return left_out


def stage_blank_assets():
    """Stages the blank app's assets: the SoundFont and no game. cargo-apk wants the folder."""
    if STAGING_ASSETS_DIR.exists():
        shutil.rmtree(STAGING_ASSETS_DIR)
    STAGING_ASSETS_DIR.mkdir(parents=True)
    shutil.copy2(BLANK_SOUNDFONT, STAGING_ASSETS_DIR / "soundfont.sf2")


# What aapt stores without compressing: the formats that are compressed already.
STORED_SUFFIXES = {
    ".jpg", ".jpeg", ".png", ".gif", ".wav", ".mp2", ".mp3", ".ogg", ".aac", ".mpg", ".mpeg",
    ".mid", ".midi", ".smf", ".jet", ".rtttl", ".imy", ".xmf", ".mp4", ".m4a", ".m4v", ".3gp",
    ".3gpp", ".3g2", ".3gpp2", ".amr", ".awb", ".wma", ".wmv", ".webm", ".mkv",
    ".wolf", ".sf2",
}


def inject_assets(apk_path, data_dir, left_out, compress="none"):
    """Adds the files `left_out` of `data_dir` to the APK as assets/Data/<path>. The names are
    UTF-8 (zipfile sets the flag for a name that is not ASCII). The compressed formats are
    stored and the rest deflated, as aapt does. Returns the number of entries added."""
    temp_dir = None
    source_dir = Path(data_dir)
    if compress != "none" and left_out:
        temp_dir = tempfile.TemporaryDirectory(prefix="easywolf-inject-")
        source_dir = Path(temp_dir.name)
        for relative in left_out:
            dest = source_dir / relative
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(Path(data_dir) / relative, dest)
        compress_release.optimize_assets(source_dir, profile=compress)

    try:
        with zipfile.ZipFile(apk_path, "a") as zf:
            present = set(zf.namelist())
            for relative in left_out:
                name = "assets/Data/" + relative.as_posix()
                if name in present:
                    fail(f"{apk_path}: {name} is in the APK already")
                stored = relative.suffix.lower() in STORED_SUFFIXES
                zf.write(
                    source_dir / relative,
                    name,
                    compress_type=zipfile.ZIP_STORED if stored else zipfile.ZIP_DEFLATED,
                )
    finally:
        if temp_dir is not None:
            temp_dir.cleanup()
    return len(left_out)


def find_java_tool(env, name):
    """`name` from the JDK in JAVA_HOME, else one on PATH; None when there is none."""
    home = env.get("JAVA_HOME")
    if home:
        for path in (Path(home) / "bin" / name, Path(home) / "bin" / f"{name}.exe"):
            if path.is_file():
                return path
    found = shutil.which(name, path=env.get("PATH"))
    return Path(found) if found else None


def find_android_jar(env, target=TARGET_SDK):
    """The `android.jar` the Java is compiled against: the target platform's, else the newest
    platform installed; None when the SDK has none."""
    jars = {}
    for key in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        root = env.get(key)
        if not root:
            continue
        for jar in (Path(root) / "platforms").glob("android-*/android.jar"):
            level = jar.parent.name.removeprefix("android-")
            if level.isdigit():
                jars.setdefault(int(level), jar)
    if target in jars:
        return jars[target]
    return jars[max(jars)] if jars else None


def javac_command(javac, android_jar, out_dir, sources):
    """javac for Java 8 class files without debug info, against the Android platform."""
    return [str(javac), "--release", "8", "-g:none", "-Xlint:-options",
            "-cp", str(android_jar), "-d", str(out_dir), *map(str, sources)]


def d8_command(d8, android_jar, out_dir, classes):
    """d8 turning the class files into `classes.dex` in `out_dir`, with the platform as library."""
    return [str(d8), "--release", "--lib", str(android_jar), "--output", str(out_dir),
            *map(str, classes)]


def check_class_names(names):
    """Stops the build when a compiled class has a `$` in its name, which is an inner or an
    anonymous class: the SDK's d8 (8.2.2) crashes with a NullPointerException on those when the
    JDK is a recent one."""
    inner = [name for name in names if "$" in name]
    if inner:
        fail(f"inner or anonymous classes ({', '.join(inner)}): d8 crashes on them; "
             "make them top-level classes in crates/wolf-android/java/")


def compile_java(env, work_dir):
    """Compiles crates/wolf-android/java/ with javac, then d8, in `work_dir`; returns the path of
    the `classes.dex`."""
    javac = find_java_tool(env, "javac")
    d8 = find_build_tool(env, "d8")
    android_jar = find_android_jar(env)
    if javac is None:
        fail("javac not found: install a JDK (8 or newer) or set JAVA_HOME; the app's Java activity is compiled with it")
    if d8 is None:
        fail("d8 not found: install the Android SDK build-tools (and set ANDROID_HOME); d8 turns the Java classes into classes.dex")
    if android_jar is None:
        fail("android.jar not found: install an Android SDK platform (and set ANDROID_HOME)")
    work_dir = Path(work_dir)
    sources = sorted(JAVA_DIR.rglob("*.java"))
    if not sources:
        fail(f"no Java sources in {JAVA_DIR}")
    classes_dir = work_dir / "classes"
    classes_dir.mkdir(parents=True, exist_ok=True)
    run(javac_command(javac, android_jar, classes_dir, sources), env)
    classes = sorted(classes_dir.rglob("*.class"))
    check_class_names([path.relative_to(classes_dir).as_posix() for path in classes])
    dex_dir = work_dir / "dex"
    dex_dir.mkdir(parents=True, exist_ok=True)
    run(d8_command(d8, android_jar, dex_dir, classes), env)
    dex = dex_dir / "classes.dex"
    if not dex.is_file():
        fail("d8 made no classes.dex")
    return dex


def run(command, env):
    """Runs a build tool, echoing it; stops the build with its output when it fails."""
    print("+ " + " ".join(command[:2]) + " ...", flush=True)
    result = subprocess.run(command, env=env, capture_output=True, text=True, encoding="utf-8")
    if result.returncode != 0:
        fail(f"{Path(command[0]).name} failed: {(result.stderr or result.stdout).strip()}")


def inject_dex(apk_path, dex_path):
    """Adds `classes.dex` to the APK."""
    with zipfile.ZipFile(apk_path, "a") as zf:
        if "classes.dex" in zf.namelist():
            fail(f"{apk_path}: classes.dex is in the APK already")
        zf.write(dex_path, "classes.dex", compress_type=zipfile.ZIP_DEFLATED)


def find_build_tool(env, name):
    """`name` from the SDK's newest build-tools, else one on PATH; None when there is none. The
    Windows SDK ships `name.exe` or `name.bat`."""
    for key in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        root = env.get(key)
        if root:
            tools = sorted(
                (path for suffix in ("", ".exe", ".bat")
                 for path in (Path(root) / "build-tools").glob(f"*/{name}{suffix}")),
                key=lambda path: path.parent.name,
            )
            if tools:
                return tools[-1]
    found = shutil.which(name, path=env.get("PATH"))
    return Path(found) if found else None


def signing_key(env, release=True):
    """(keystore, password) the build signs with: cargo-apk's release keystore from the
    environment, or the debug one for a `--dev` build."""
    if release:
        keystore = env.get("CARGO_APK_RELEASE_KEYSTORE")
        password = env.get("CARGO_APK_RELEASE_KEYSTORE_PASSWORD", "")
    else:
        keystore = str(Path.home() / ".android" / "debug.keystore")
        password = "android"
    if not keystore or not Path(keystore).is_file():
        fail(f"signing keystore not found ({keystore or 'CARGO_APK_RELEASE_KEYSTORE not set'})")
    return keystore, password


def align_and_sign(apk_path, env, release=True):
    """Zip-aligns the APK and signs it with the keystore the build used, in place. Adding files
    (the dex, the files aapt refuses) breaks both, and the alignment comes first because the
    signature covers it."""
    zipalign = find_build_tool(env, "zipalign")
    apksigner = find_build_tool(env, "apksigner")
    if zipalign is None or apksigner is None:
        fail("zipalign and apksigner (Android SDK build-tools) are needed to add classes.dex to the APK")
    keystore, password = signing_key(env, release)
    apk_path = Path(apk_path)
    aligned = apk_path.with_name(apk_path.stem + ".aligned.apk")
    try:
        for command in (
            [str(zipalign), "-p", "-f", "4", str(apk_path), str(aligned)],
            [str(apksigner), "sign", "--ks", keystore, "--ks-pass", f"pass:{password}", str(aligned)],
            [str(apksigner), "verify", str(aligned)],
        ):
            print("+ " + " ".join(command[:2]) + " ...", flush=True)
            result = subprocess.run(command, env=env, capture_output=True, text=True, encoding="utf-8")
            if result.returncode != 0:
                fail(f"{Path(command[0]).name} failed: {(result.stderr or result.stdout).strip()}")
        os.replace(aligned, apk_path)
    finally:
        aligned.unlink(missing_ok=True)
        # apksigner leaves the signature file of the output beside it.
        Path(str(aligned) + ".idsig").unlink(missing_ok=True)


def build_command(release=True, features=()):
    """The `cargo apk build` command line for the engine app, with the crate `features`."""
    command = ["cargo", "apk", "build"]
    if release:
        command.append("--release")
    command.extend(["-p", "wolf-android"])
    if features:
        command.extend(["--features", ",".join(features)])
    return command


def build_apk(release=True, env=None, features=()):
    """Invokes cargo apk build and returns the output APK path."""
    command = build_command(release, features)

    print("+ " + " ".join(command), flush=True)
    result = subprocess.run(command, cwd=ROOT, env=env)
    if result.returncode != 0:
        fail("cargo apk build failed")

    profile = "release" if release else "debug"
    apk_path = ROOT / "target" / profile / "apk" / "main.apk"
    if not apk_path.is_file():
        fail(f"cargo-apk did not produce {apk_path}")
    return apk_path


def check_data_entries(names, expected):
    """The ways the APK's entries `names` differ from the Data files `expected` (paths relative
    to Data, as `walk_assets` gives them, plus any file added to Data): a count mismatch first,
    then the entries missing and unexpected."""
    prefix = "assets/Data/"
    found = {name[len(prefix):] for name in names if name.startswith(prefix) and not name.endswith("/")}
    wanted = {Path(relative).as_posix() for relative in expected}
    wrong = []
    if len(found) != len(wanted):
        wrong.append(f"asset count mismatch in APK: {len(found)} vs expected {len(wanted)}")
    for label, extra in (("missing", sorted(wanted - found)), ("unexpected", sorted(found - wanted))):
        if extra:
            shown = ", ".join(extra[:3]) + (f" and {len(extra) - 3} more" if len(extra) > 3 else "")
            wrong.append(f"{label} in APK: {shown}")
    return wrong


def declares_permission(manifest, name):
    """Whether the compiled manifest (`AndroidManifest.xml`, binary XML) names the permission:
    its strings are UTF-8 or UTF-16, whichever aapt chose. Needs no SDK tool."""
    return name.encode("utf-8") in manifest or name.encode("utf-16-le") in manifest


def check_flavour(manifest, storage):
    """The ways the compiled manifest differs from the flavour: the storage app declares
    MANAGE_EXTERNAL_STORAGE, the default one never does."""
    declared = declares_permission(manifest, STORAGE_PERMISSION)
    if declared and not storage:
        return [f"the default build declares {STORAGE_PERMISSION}; only --storage may"]
    if storage and not declared:
        return [f"the storage build does not declare {STORAGE_PERMISSION}"]
    return []


def smoke_check(apk_path, expected_assets, soundfonts, midi_count=0, blank=False, storage=False):
    """Verifies APK contents: native so, manifest, and asset tree parity. `expected_assets` are
    the files the APK's Data folder is to hold, relative to it. The blank app has no assets to
    compare. `storage` is the storage flavour, the only one that declares MANAGE_EXTERNAL_STORAGE."""
    with zipfile.ZipFile(apk_path, "r") as zf:
        namelist = set(zf.namelist())

        if "lib/arm64-v8a/libmain.so" not in namelist:
            fail(f"{apk_path}: missing native library lib/arm64-v8a/libmain.so")
        if "AndroidManifest.xml" not in namelist:
            fail(f"{apk_path}: missing AndroidManifest.xml")
        if "classes.dex" not in namelist:
            fail(f"{apk_path}: missing classes.dex (the manifest's activity is in it)")
        wrong = check_flavour(zf.read("AndroidManifest.xml"), storage)
        if wrong:
            fail(f"{apk_path}: " + "; ".join(wrong))
        if blank:
            if "assets/soundfont.sf2" not in namelist:
                fail(f"{apk_path}: expected assets/soundfont.sf2 was not packaged")
            size = Path(apk_path).stat().st_size
            if size > BLANK_APK_MAX_BYTES:
                fail(f"{apk_path}: {size / 1e6:.1f} MB is too big for the blank app "
                     f"(at most {BLANK_APK_MAX_BYTES / 1e6:.1f} MB)")
            print("Smoke check passed: valid APK container, native library, classes.dex, "
                  "manifest and SoundFont present")
            return

        wrong = check_data_entries(namelist, expected_assets)
        if wrong:
            fail(f"{apk_path}: " + "; ".join(wrong))

        if (soundfonts or midi_count) and "assets/soundfont.sf2" not in namelist:
            fail(f"{apk_path}: expected assets/soundfont.sf2 was not packaged")

    print(f"Smoke check passed: valid APK container, {len(expected_assets)} asset files verified")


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


def set_orientation(cargo_text, orientation):
    """`cargo_text` with the `orientation = "..."` line of the activity's section set."""
    section = "[package.metadata.android.application.activity]"
    lines = cargo_text.splitlines(keepends=True)
    in_section = False
    for at, line in enumerate(lines):
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = stripped == section
        elif in_section and re.match(r"orientation\s*=", stripped):
            lines[at] = re.sub(
                r'^(\s*orientation\s*=\s*)"[^"]*"',
                lambda match: f'{match.group(1)}"{orientation}"',
                line,
                count=1,
            )
            return "".join(lines)
    raise ValueError(f"no `orientation` line in {section}")


def check_task_lines(cargo_text):
    """The ways the activity's section of Cargo.toml lacks the lines that keep the running task when
    the launcher icon is tapped: `launch_mode = "singleTask"` and `always_retain_task_state = true`."""
    in_section = False
    found = {}
    for line in cargo_text.splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = stripped == ACTIVITY_SECTION
        elif in_section:
            match = re.match(r"(launch_mode|always_retain_task_state)\s*=\s*(.*?)\s*(#.*)?$", stripped)
            if match:
                found[match.group(1)] = match.group(2)
    wrong = []
    if found.get("launch_mode") != f'"{ACTIVITY_LAUNCH_MODE}"':
        wrong.append(f'`launch_mode = "{ACTIVITY_LAUNCH_MODE}"` is not in {ACTIVITY_SECTION}')
    if found.get("always_retain_task_state") != "true":
        wrong.append(f"`always_retain_task_state = true` is not in {ACTIVITY_SECTION}")
    return wrong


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


def add_permission(cargo_text, name):
    """`cargo_text` with a `[[package.metadata.android.uses_permission]]` entry for `name` after
    the last one there, in the file's own line endings."""
    table = "[[package.metadata.android.uses_permission]]"
    newline = "\r\n" if "\r\n" in cargo_text else "\n"
    lines = cargo_text.splitlines(keepends=True)
    in_table = False
    last = None
    for at, line in enumerate(lines):
        stripped = line.strip()
        if stripped.startswith("["):
            in_table = stripped == table
        elif in_table and re.match(r"name\s*=", stripped):
            if re.fullmatch(rf'name\s*=\s*"{re.escape(name)}"', stripped):
                raise ValueError(f"{name} is declared already")
            last = at
    if last is None:
        raise ValueError(f"no entry in {table}")
    if not lines[last].endswith(("\n", "\r")):
        lines[last] += newline
    lines.insert(last + 1, f'{newline}{table}{newline}name = "{name}"{newline}')
    return "".join(lines)


def read_game_title(data_dir):
    """The title of the game in `data_dir`, read by the engine from its Game.dat
    (`cargo run -p wolf-tools --bin game_title`) as UTF-8; None when it cannot be read."""
    command = ["cargo", "run", "-q", "-p", "wolf-tools", "--bin", "game_title", "--", str(data_dir)]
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
    icon_files: dict = None  # res/-relative path -> PNG bytes, or None to remove the file, when the game's own icon is used
    orientation: str = BLANK_ORIENTATION
    permissions: tuple = tuple(PERMISSIONS)  # what the manifest is to ask for, and nothing else
    features: tuple = ()  # the wolf-android cargo features the build turns on


def find_game_exe(game_dir):
    """The `Game.exe` or `GamePro.exe` in `game_dir`, in any letter case; None without one."""
    if game_dir is None or not game_dir.is_dir():
        return None
    for name in ("game.exe", "gamepro.exe"):
        for path in sorted(game_dir.iterdir()):
            if path.is_file() and path.name.lower() == name:
                return path
    return None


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
        detail = f"generic EasyWolf icon ({found.detail})"
    return Identity(label, source, package_id(name, label), found.kind, detail, icon_files, GAME_ORIENTATION)


def blank_identity():
    return Identity(BLANK_LABEL, "default", BLANK_PACKAGE, "generic", "generic EasyWolf icon (blank app)")


def storage_identity():
    """The blank app's storage flavour: its own name and id (installs beside the default build), the
    blank app's icon and orientation, All files access and the feature that asks for it."""
    return Identity(
        STORAGE_LABEL, "--storage", STORAGE_PACKAGE, "generic", "generic EasyWolf icon (blank app)",
        permissions=(*PERMISSIONS, STORAGE_PERMISSION), features=(STORAGE_FEATURE,),
    )


class BuildFiles:
    """Every file the build changes goes through `write`, which keeps its original bytes (or
    that it did not exist). Leaving the `with` block, normally or by an error or Ctrl-C, puts
    them all back, removes the files that were created and the staged assets folder."""

    def __init__(self, staging=STAGING_ASSETS_DIR, root=ANDROID_CRATE_DIR):
        self.staging = staging
        self.root = root
        self.originals = {}

    def write(self, path, content):
        """Writes `content` to `path`; `None` removes the file for the length of the build
        (and the folders that leaves empty)."""
        path = Path(path)
        if path not in self.originals:
            self.originals[path] = path.read_bytes() if path.is_file() else None
        if content is None:
            path.unlink(missing_ok=True)
            self.prune_empty_parents(path)
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

    def prune_empty_parents(self, path):
        """Removes the folders above `path`, up to but not including the root, that hold nothing."""
        parent = path.parent
        while self.root in parent.parents and parent.is_dir() and not any(parent.iterdir()):
            parent.rmdir()
            parent = parent.parent

    def clear_staging(self):
        if self.staging.exists():
            shutil.rmtree(self.staging)

    def restore(self):
        for path, original in reversed(list(self.originals.items())):
            try:
                if original is not None:
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(original)
                    continue
                path.unlink(missing_ok=True)
                self.prune_empty_parents(path)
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
    """Puts the identity into the files cargo-apk builds from: the manifest's package id,
    orientation and extra permissions, the name, the icon. The blank app's are the committed ones,
    left as they are."""
    manifest = CARGO_TOML.read_bytes().decode("utf-8")
    problems = check_task_lines(manifest)
    if problems:
        fail("; ".join(problems))
    changed = set_orientation(manifest, identity.orientation)
    if identity.package != BLANK_PACKAGE:
        changed = set_package_id(changed, identity.package)
    for permission in identity.permissions:
        if permission not in PERMISSIONS:
            changed = add_permission(changed, permission)
    if changed != manifest:
        build.write(CARGO_TOML, changed.encode("utf-8"))
    if identity.label != BLANK_LABEL:
        build.write(STRINGS_XML, strings_xml(identity.label).encode("utf-8"))
    for relative, content in (identity.icon_files or {}).items():
        build.write(RES_DIR / relative, content)


# --- the APK's manifest, read back with aapt ------------------------------------------------------


def find_aapt(env):
    """The `aapt` of the SDK's newest build-tools, else one on PATH; None when there is none."""
    return find_build_tool(env, "aapt")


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
        "launchable_activity": first(r"^launchable-activity: name='([^']*)'"),
        "permissions": re.findall(r"^uses-permission(?:-sdk-23)?: name='([^']*)'", text, re.MULTILINE),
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
    elif badging["launchable_activity"] != ACTIVITY_CLASS:
        wrong.append(f"launchable activity {badging['launchable_activity']!r}, expected {ACTIVITY_CLASS!r}")
    expected = sorted(identity.permissions)
    if sorted(set(badging["permissions"])) != expected:
        wrong.append(f"permissions {badging['permissions']!r}, expected only {expected!r}")
    return wrong


def parse_orientation(xmltree):
    """The `android:screenOrientation` of the activity in `aapt dump xmltree` of the manifest, by
    name; the hex value when it is none of the two the packager writes; None when it has none."""
    match = re.search(r"android:screenOrientation\([^)]*\)=\(type 0x\w+\)0x([0-9a-fA-F]+)", xmltree)
    if not match:
        return None
    value = int(match.group(1), 16)
    return ORIENTATION_NAMES.get(value, f"0x{value:x}")


def check_orientation(xmltree, identity):
    """The ways the manifest's screen orientation differs from the one written for `identity`."""
    found = parse_orientation(xmltree)
    if found is None:
        return ["no screen orientation in the manifest"]
    if found != identity.orientation:
        return [f"screen orientation {found!r}, expected {identity.orientation!r}"]
    return []


def parse_launch_mode(xmltree):
    """The `android:launchMode` of the activity in `aapt dump xmltree` of the manifest, by name; the
    hex value when it is none of the four; None when it has none (the default, `standard`)."""
    match = re.search(r"android:launchMode\([^)]*\)=\(type 0x\w+\)0x([0-9a-fA-F]+)", xmltree)
    if not match:
        return None
    value = int(match.group(1), 16)
    return LAUNCH_MODE_NAMES.get(value, f"0x{value:x}")


def parse_always_retain_task_state(xmltree):
    """Whether the activity has `android:alwaysRetainTaskState` on; None when it has none."""
    match = re.search(r"android:alwaysRetainTaskState\([^)]*\)=\(type 0x\w+\)0x([0-9a-fA-F]+)", xmltree)
    if not match:
        return None
    return int(match.group(1), 16) != 0


def check_task_behavior(xmltree):
    """The ways the manifest's activity would not keep the running task when the launcher icon is
    tapped: it is `singleTask` and always retains its task state."""
    wrong = []
    launch_mode = parse_launch_mode(xmltree)
    if launch_mode != ACTIVITY_LAUNCH_MODE:
        wrong.append(f"launch mode {launch_mode or 'standard'!r}, expected {ACTIVITY_LAUNCH_MODE!r}")
    if parse_always_retain_task_state(xmltree) is not True:
        wrong.append("alwaysRetainTaskState is not on")
    return wrong


def smoke_check_identity(apk_path, identity, env):
    """Asserts with aapt that the APK's package, label, icon and screen orientation are the ones
    written for it. Skipped, with a note, when the SDK has no aapt."""
    aapt = find_aapt(env)
    if aapt is None:
        print("Smoke check: aapt not found; package id, label, icon and orientation not checked")
        return
    result = subprocess.run(
        [str(aapt), "dump", "badging", str(apk_path)], capture_output=True, text=True, encoding="utf-8"
    )
    if result.returncode != 0:
        print(f"Smoke check: aapt could not read the APK ({result.stderr.strip()}); identity not checked")
        return
    badging = parse_badging(result.stdout)
    wrong = check_identity(badging, identity)
    tree = subprocess.run(
        [str(aapt), "dump", "xmltree", str(apk_path), "AndroidManifest.xml"],
        capture_output=True, text=True, encoding="utf-8",
    )
    if tree.returncode == 0:
        wrong += check_orientation(tree.stdout, identity)
        wrong += check_task_behavior(tree.stdout)
    else:
        print(
            f"Smoke check: aapt could not read the manifest ({tree.stderr.strip()}); "
            "orientation and launch mode not checked"
        )
    if wrong:
        fail(f"{apk_path}: " + "; ".join(wrong))
    print(
        f"Smoke check passed: package {badging['package']}, label {badging['label']!r}, "
        f"icon {badging['icon']}, launchable {badging['launchable_activity']}, "
        f"permissions {', '.join(badging['permissions'])}, orientation {identity.orientation}, "
        f"launch mode {ACTIVITY_LAUNCH_MODE}"
    )


def resolve_game(args):
    """The package's name, the game folder and its Data folder: `--data` names the Data folder
    of any game, `--target` a named target in the local game directory."""
    if args.data:
        data_dir = Path(args.data).resolve()
        if not data_dir.is_dir():
            fail(f"{data_dir} is not a folder")
        game_dir = data_dir.parent
        return game_dir.name or "game", game_dir, data_dir
    target = args.target or DEFAULT_TARGET
    folder = TARGETS.get(target)
    if folder is None:
        fail(f"unknown target '{target}' (one of: {', '.join(TARGETS)})")
    game_dir = TARGETS_DIR / folder
    data_dir = game_dir / "Data"
    if not data_dir.is_dir():
        fail(f"{data_dir} not found; pass --data DIR")
    return target, game_dir, data_dir


class PrebuiltError(ValueError):
    """A --prebuilt run cannot go on: no wolf-desktop, a template that is not one, or a failed pack."""


def find_wolf_desktop(explicit=None):
    """The wolf-desktop executable that repacks templates: `explicit` (which must exist), else the
    PATH's, else target/release/ of this checkout; None when there is none."""
    if explicit:
        path = Path(explicit)
        if not path.is_file():
            raise PrebuiltError(f"wolf-desktop {path} not found (--wolf-desktop)")
        return path
    found = shutil.which(WOLF_DESKTOP_NAME)
    if found:
        return Path(found)
    local = ROOT / "target" / "release" / WOLF_DESKTOP_NAME
    return local if local.is_file() else None


def require_wolf_desktop(explicit, what):
    """The wolf-desktop executable, or a PrebuiltError that says how to get one."""
    found = find_wolf_desktop(explicit)
    if found is None:
        raise PrebuiltError(
            f"no wolf-desktop to repack {what}: give --wolf-desktop PATH, put wolf-desktop on the PATH "
            f"or build it (`cargo build --release -p wolf-desktop`)"
        )
    return found


def pack_command(wolf_desktop, game, targets, out_dir, template_dir=None, compress="none",
                 include_saves=False):
    """Build the `wolf-desktop --pack` command line."""
    command = [str(wolf_desktop), "--pack", str(game), "--targets", targets, "--out", str(out_dir)]
    if template_dir is not None:
        command += ["--template-dir", str(template_dir)]
    if compress != "none":
        command += ["--compress", compress]
    if include_saves:
        command.append("--include-saves")
    return command


def run_pack(command, run=subprocess.run):
    """Runs a `wolf-desktop --pack` command; PrebuiltError when it cannot start or fails."""
    print("+ " + " ".join(command), flush=True)
    try:
        failed = run(command).returncode != 0
    except OSError as error:
        raise PrebuiltError(f"wolf-desktop could not run ({error.strerror or error})") from error
    if failed:
        raise PrebuiltError("wolf-desktop --pack failed")


def check_apk_template(apk):
    """Raises PrebuiltError unless `apk` is a file that looks like the released Android template."""
    apk = Path(apk)
    if not apk.is_file():
        raise PrebuiltError(f"the template APK {apk} was not found")
    if not zipfile.is_zipfile(apk):
        raise PrebuiltError(f"the template {apk} is not an APK (not a zip file)")
    with zipfile.ZipFile(apk) as archive:
        if "AndroidManifest.xml" not in archive.namelist():
            raise PrebuiltError(f"the template {apk} is not an APK (no AndroidManifest.xml)")


def template_apk(template):
    """The APK that `template` names: the file itself, or easywolf-android.apk of a folder."""
    template = Path(template)
    if template.is_dir():
        template = template / APK_TEMPLATE_NAME
        if not template.is_file():
            raise PrebuiltError(f"{template.parent} holds no {APK_TEMPLATE_NAME}")
    return template


def package_prebuilt_apk(args, run=subprocess.run):
    """--prebuilt: the game's APK from the released template, made by `wolf-desktop --pack`; nothing
    is built or signed here. Raises PrebuiltError."""
    if args.blank or args.storage:
        raise PrebuiltError("--prebuilt repacks the template with a game: it cannot take --blank or --storage")
    if args.soundfont or args.dev:
        raise PrebuiltError("--prebuilt takes neither --soundfont nor --dev (the SoundFont comes "
                            "from the game or the template, and the template is already a release build)")
    name, game_dir, _data_dir = resolve_game(args)
    apk = None
    if args.template:
        template = Path(args.template)
        if not template.exists():
            raise PrebuiltError(f"the template {template} was not found")
        apk = template_apk(template)
        check_apk_template(apk)
    wolf_desktop = require_wolf_desktop(args.wolf_desktop, "an APK")

    out_dir = Path(args.out_dir)
    if not out_dir.is_absolute():
        out_dir = ROOT / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    print(f"Repacking the prebuilt Android template for '{name}'...")
    print(f"  Game:        {game_dir}")
    print(f"  Template:    {apk if apk else 'wolf-desktop template cache'}")
    print(f"  Output dir:  {out_dir}")

    with tempfile.TemporaryDirectory(prefix="easywolf-template-") as work:
        template_dir = None
        if apk is not None:
            if apk.name == APK_TEMPLATE_NAME:
                template_dir = apk.parent
            else:  # wolf-desktop looks templates up by their release names
                template_dir = Path(work)
                shutil.copy2(apk, template_dir / APK_TEMPLATE_NAME)
        command = pack_command(wolf_desktop, game_dir, "android", out_dir, template_dir, args.compress,
                               args.include_saves)
        run_pack(command, run=run)

    apks = sorted(out_dir.glob("*.apk"))
    print(f"OK: {', '.join(str(a) for a in apks) if apks else out_dir}")


def refuse_storage_with_a_game(args):
    """Stops the run when --storage is asked for with a game: the storage flavour is the engine app, and
    a packaged game APK cannot be a storage build."""
    if args.storage and (args.data or args.target):
        fail("--storage is the engine app with All files access, not a game: it takes neither "
             "--data nor --target (a packaged game APK cannot be a storage build)")


def package_apk(args):
    if args.prebuilt or args.template:
        try:
            package_prebuilt_apk(args)
        except PrebuiltError as error:
            fail(str(error))
        return
    refuse_storage_with_a_game(args)
    storage = args.storage
    blank = args.blank or storage  # the storage flavour is a flavour of the blank app
    if blank:
        if args.data or args.soundfont:
            fail("--blank and --storage package no game: they take neither --data nor --soundfont")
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
    dest_apk = out_dir / (STORAGE_APK if storage else BLANK_APK if blank else f"{name}.apk")

    if storage:
        print("Packaging the storage Android app (no game; All files access)...")
    elif blank:
        print("Packaging the blank Android app (no game)...")
    else:
        print(f"Packaging Android APK for '{name}'...")
    if not blank:
        print(f"  Source Data: {data_dir}")
    print(f"  Output APK:  {dest_apk}")

    if storage:
        identity = storage_identity()
    elif blank:
        identity = blank_identity()
    else:
        identity = game_identity(name, game_dir, data_dir)
    print(f"  Name:        {identity.label} ({identity.label_source})")
    print(f"  Package id:  {identity.package}")
    print(f"  Icon:        {identity.icon_detail}")

    staged_count = 0
    staged_size = 0
    midi_count = 0
    left_out = []
    expected_assets = set()
    # Compiled before the slow build, so that a missing javac or d8, or an inner class, stops the
    # run early.
    java_dir = tempfile.TemporaryDirectory(prefix="easywolf-java-")
    dex = compile_java(env, java_dir.name)
    # Every file the build changes is put back when the block ends, also on an error or Ctrl-C.
    with BuildFiles() as build:
        build.clear_staging()  # nothing of an earlier run is packaged
        write_identity(build, identity)
        if blank:
            stage_blank_assets()
        else:
            record = version_record(game_dir, data_dir)
            release_files.report(data_dir, args.include_saves)
            left_out = stage_assets(data_dir, soundfonts, record, args.include_saves)
            if args.compress != "none":
                compress_release.optimize_assets(STAGING_ASSETS_DIR / "Data", profile=args.compress)
            staged_count, staged_size = tree_stats(STAGING_ASSETS_DIR / "Data")
            midi_count = count_midi(STAGING_ASSETS_DIR / "Data" / "BGM")
            # What the Data folder is to hold: the source's files that pass the filter, and the
            # SoundFont staged beside them.
            expected_assets = {path.as_posix() for path in walk_assets(data_dir, args.include_saves)}
            if soundfonts:
                expected_assets.add("soundfont.sf2")
            if record is not None:
                expected_assets.add(EXE_VERSION_RECORD)
        built_apk = build_apk(release=not args.dev, env=env, features=identity.features)
        shutil.copy2(built_apk, dest_apk)

    # One step adds what cargo-apk does not: the dex, and the files aapt refuses. Adding breaks the
    # alignment and the signature, so the APK is aligned and signed once afterwards.
    inject_dex(dest_apk, dex)
    java_dir.cleanup()
    if left_out:
        print(f"  Adding {len(left_out)} files aapt refuses (non-ASCII names) to the APK...")
        inject_assets(dest_apk, data_dir, left_out, compress=args.compress)
    align_and_sign(dest_apk, env, release=not args.dev)

    apk_size_mb = dest_apk.stat().st_size / (1024 * 1024)
    print(f"Packaged {name}: {dest_apk} ({apk_size_mb:.1f} MB)")
    if not blank:
        print(f"  Assets:     {staged_count + len(left_out)} files, {staged_size / 1e6:.1f} MB staged"
              + (f", {len(left_out)} added after the build" if left_out else ""))
        print(f"  SoundFonts: {', '.join(s.name for s in soundfonts) or 'none'}")

    if not args.no_smoke:
        smoke_check(dest_apk, expected_assets, soundfonts, midi_count, blank, storage)
        smoke_check_identity(dest_apk, identity, env)
    print(f"OK: {dest_apk}")


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--data", help="the Data folder of the game to package")
    parser.add_argument("--target", choices=sorted(TARGETS),
                        help=f"a reference game in .targets/, when --data is not given "
                             f"(default: {DEFAULT_TARGET})")
    parser.add_argument("--blank", action="store_true",
                        help="package no game: the blank app that lists the games on the device")
    parser.add_argument("--storage", action="store_true",
                        help="the engine app's storage flavour (implies --blank): All files access "
                             f"({STORAGE_PERMISSION}), built with the {STORAGE_FEATURE} feature as "
                             f"{STORAGE_LABEL!r}, id {STORAGE_PACKAGE}; refused with --data or --target")
    parser.add_argument("--out-dir", default="dist/android")
    parser.add_argument("--compress", choices=compress_release.PROFILES, default="none",
                        help="asset compression profile: none (default), lossless (oxipng), balanced, or lossy")
    parser.add_argument("--soundfont", type=Path,
                        help="a .sf2 to bundle in addition to any beside the game")
    parser.add_argument("--include-saves", action="store_true", default=release_files.asked(),
                        help=release_files.HELP)
    parser.add_argument("--dev", action="store_true", help="build debug APK instead of release")
    parser.add_argument("--no-smoke", action="store_true", help="skip post-build smoke check")
    parser.add_argument("--prebuilt", action="store_true",
                        help="repack the released easywolf-android.apk with `wolf-desktop --pack` "
                             "instead of building (no cargo-apk, aapt, zipalign or apksigner)")
    parser.add_argument("--template", type=Path,
                        help=f"the template {APK_TEMPLATE_NAME}, or a folder holding it (implies "
                             "--prebuilt; default: wolf-desktop's template cache)")
    parser.add_argument("--wolf-desktop", type=Path,
                        help="the wolf-desktop executable for --prebuilt (default: the PATH's, "
                             "else target/release/wolf-desktop)")
    return parser.parse_args(argv)


def main():
    args = parse_args()
    # A termination signal ends the run through the same cleanup as Ctrl-C.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    package_apk(args)


if __name__ == "__main__":
    main()
