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
    version     the version of the game's Game.exe (else GamePro.exe), which numbers its v3
                saves, is written to Data/easywolf-exe-version.txt (beside the archives
                when there is no Data); a record the game has is kept
    icon        the icon of the Game.exe beside Data, written out as an .ico file and linked
                into the new Game.exe; no Game.exe, a stock or unreadable icon: the generic
                EasyWolf icon

The cross-build is tools/build_windows.py's (rust-lld and the MSVC libraries of the Windows
drive, llvm-rc for the icon); see there for what it needs.

--platform linux makes a standalone folder instead, and --platform macos an application bundle.
Both are built natively (`cargo build --release -p wolf-desktop` on the machine that runs this,
so run it on Linux or on a Mac; nothing is cross-compiled):

    dist/desktop/<Game title>/                 linux
        Game                the engine
        Game.ini, Data/     as above (or the .wolf archives)
        icon.png            the game's own icon, else the generic EasyWolf one
        <title-slug>.desktop   the FreeDesktop launcher entry (Exec=./Game)
        Readme.txt ..       the documents

    dist/desktop/<Game title>.app/Contents/    macos
        Info.plist          bundle identifier, executable name, version
        MacOS/Game          the engine
        Resources/          Data/ (or the archives), Game.ini, icon.png, the documents

--prebuilt (or --template) packages from a released template instead of building: no cargo,
tools/build_windows.py or llvm-rc is run.
    --template DIR (or no --template)   `wolf-desktop --pack GAME --targets PLATFORM --out DIR`
                                        does it all, icon included; wolf-desktop is --wolf-desktop,
                                        else the PATH's, else target/release/. DIR holds the
                                        released files (easywolf-windows-<arch>.exe,
                                        easywolf-linux-<arch>, easywolf-macos-universal.zip);
                                        without --template wolf-desktop uses its template cache.
    --template FILE                     the folder is assembled here from that one file (the .exe,
                                        the Linux binary, or the macOS zip), as for a built engine;
                                        a Windows Game.exe keeps the template's icon (injecting the
                                        game's needs wolf-desktop), a message says so.
Without wolf-desktop and without a --template, the run stops and says what to give.

Usage:
    python3 tools/package_desktop.py --game PATH [--platform windows|linux|macos]
                                     [--out-dir dist/desktop] [--target-dir DIR]
    python3 tools/package_desktop.py --game PATH --prebuilt [--template FILE_OR_DIR]
                                     [--wolf-desktop PATH] [--platform ...] [--out-dir ...]
"""

import argparse
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

sys.path.insert(0, str(Path(__file__).resolve().parent))

import build_windows  # noqa: E402
import compress_release  # noqa: E402
import icon_image  # noqa: E402
import package_apk  # noqa: E402
import pe_icon  # noqa: E402
import release_files  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent

# Documents copied from the game's folder, by extension.
DOC_EXTENSIONS = {".txt", ".html", ".htm", ".md"}
# Font and soundfont files beside the game.
FONT_EXTENSIONS = {".ttf", ".otf", ".ttc"}
EXTRA_ASSET_EXTENSIONS = FONT_EXTENSIONS | {".sf2"}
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
        # Placed by `copy_game_files` itself.
        and path.name.lower() != package_apk.EXE_VERSION_RECORD
        and path.suffix.lower() in DOC_EXTENSIONS
        and path.stem.lower() not in NOT_DOCS
    )


def is_game_asset(path):
    if not path.is_file():
        return False
    suffix = path.suffix.lower()
    if suffix in EXTRA_ASSET_EXTENSIONS:
        return True
    if suffix == ".wolfx":
        lower = path.name.lower()
        return any(lower.endswith(ext + ".wolfx") for ext in FONT_EXTENSIONS)
    return False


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


def prepare_release_dir(release, game_dir):
    """Empties the way for the release folder `release`: an earlier folder (or file) of that
    name is removed and an empty folder is made. The game's own folder, or one above it, is
    refused. Returns the resolved game folder."""
    release = Path(release)
    game_dir = Path(game_dir).resolve()
    if release.resolve() == game_dir or release.resolve() in game_dir.parents:
        raise ValueError(f"the release folder {release} would replace the game's own folder")
    if release.is_symlink() or release.is_file():
        release.unlink()
    elif release.exists():
        shutil.rmtree(release)
    release.mkdir(parents=True)
    return game_dir


def copy_ini(game_dir, destination):
    """Copies the game's Game.ini into `destination`, or writes the default one."""
    ini = child(game_dir, "Game.ini")
    if ini is not None and ini.is_file():
        shutil.copy2(ini, destination / "Game.ini")
    else:
        (destination / "Game.ini").write_bytes(DEFAULT_GAME_INI.replace("\n", "\r\n").encode("ascii"))


def copy_data_folder(data_dir, destination, include_saves):
    """Copies the Data folder `data_dir` without junk and private files."""
    private = release_files.ignore(data_dir, include_saves)
    shutil.copytree(data_dir, destination / "Data",
                    ignore=lambda folder, names: ignore_junk(folder, names) + private(folder, names))


def is_archive(path):
    return path.is_file() and path.suffix.lower() == ".wolf"


def is_shared_doc(path):
    return is_doc(path) and not release_files.is_private_file(path.name, path)


def copy_beside(game_dir, destination):
    """Copies the files beside the game that are its own: archives, documents, extra assets."""
    for wanted in (is_archive, is_shared_doc, is_game_asset):
        for path in sorted(game_dir.iterdir()):
            if wanted(path):
                shutil.copy2(path, destination / path.name)


def write_version_record(game_dir, data_dir, destination):
    record = package_apk.version_record(game_dir, data_dir)
    if record is not None:
        folder = destination / "Data" if data_dir is not None else destination
        (folder / package_apk.EXE_VERSION_RECORD).write_bytes(record)


def releases_folder(game_dir, destination):
    """The folder of `game_dir` that holds `destination`; `destination` itself when outside."""
    made = Path(destination).resolve()
    game = Path(game_dir).resolve()
    return next((path for path in (made, *made.parents) if path.parent == game), made)


def handle_saves(game_dir, data_dir, destination, include_saves):
    """Saves beside the Data folder: named when left out, else copied to their own places. The
    folder the releases are written to may lie in the game's."""
    out_dir = releases_folder(game_dir, destination)
    if not include_saves:
        saves = [relative for relative, _ in release_files.saves_in(game_dir, skip=[out_dir])]
        if saves:
            print(release_files.left_out_line(saves))
        return
    skip = [out_dir] + ([data_dir] if data_dir is not None else [])
    for relative, save in release_files.saves_in(game_dir, skip=skip):
        (destination / relative).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(save, destination / relative)


def copy_game_files(game_dir, data_dir, destination, include_saves=False):
    """Copies what is the game's into `destination`: Game.ini (else the default one), the Data
    folder without junk, the .wolf archives and the documents beside the game. Save files are
    left out and named unless `include_saves`; EasyWolf's own files and keys always are."""
    copy_ini(game_dir, destination)
    if data_dir is not None:
        copy_data_folder(data_dir, destination, include_saves)
    copy_beside(game_dir, destination)
    write_version_record(game_dir, data_dir, destination)
    handle_saves(game_dir, data_dir, destination, include_saves)


def copy_executable(exe, destination):
    """Copies the engine executable to `destination` and makes it runnable."""
    shutil.copy2(exe, destination)
    destination.chmod(destination.stat().st_mode | 0o111)


def assemble_release(game_dir, data_dir, release, exe, compress="none", include_saves=False):
    """Builds the release folder `release` from the game in `game_dir` (its Data folder is
    `data_dir`, or None for a game with archives only) and the engine executable `exe`.
    An earlier folder of the same name is replaced. Returns `release`."""
    release = Path(release)
    game_dir = prepare_release_dir(release, game_dir)
    shutil.copy2(exe, release / "Game.exe")
    copy_game_files(game_dir, data_dir, release, include_saves)
    if compress != "none" and (release / "Data").is_dir():
        compress_release.optimize_assets(release / "Data", profile=compress)
    check_clean(release)
    return release


def slug_of(title):
    """`title` as a lower case ASCII slug (words joined by hyphens), "game" when none is left.
    It names the launcher entry and ends the bundle identifier."""
    return re.sub(r"[^a-z0-9]+", "-", (title or "").lower()).strip("-") or "game"


def desktop_entry(title):
    """The FreeDesktop launcher entry of the Linux release, run from the release folder."""
    name = re.sub(r"[\x00-\x1f\x7f]+", " ", title)
    return (
        "[Desktop Entry]\nType=Application\n"
        f"Name={name}\nExec=./Game\nIcon=icon\nTerminal=false\nCategories=Game;\n"
    )


def info_plist(title):
    """The Info.plist of the macOS bundle for the game called `title`."""
    name = escape(title)
    entries = [
        ("CFBundleExecutable", "Game"),
        ("CFBundleIdentifier", f"com.easywolf.game.{slug_of(title)}"),
        ("CFBundleName", name),
        ("CFBundleDisplayName", name),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleVersion", "1.0.0"),
        ("CFBundleShortVersionString", "1.0.0"),
        ("CFBundleIconFile", "icon"),
    ]
    body = "".join(f"    <key>{key}</key>\n    <string>{value}</string>\n" for key, value in entries)
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" '
        '"http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
        f'<plist version="1.0">\n<dict>\n{body}</dict>\n</plist>\n'
    )


def assemble_linux(game_dir, data_dir, release, exe, title, icon, compress="none", include_saves=False):
    """Builds the standalone Linux folder `release`: the engine as Game, Game.ini, Data (or the
    archives), `icon` (PNG bytes) as icon.png, the launcher entry and the documents. An earlier
    folder of the same name is replaced. Returns `release`."""
    release = Path(release)
    game_dir = prepare_release_dir(release, game_dir)
    copy_executable(exe, release / "Game")
    copy_game_files(game_dir, data_dir, release, include_saves)
    if compress != "none" and (release / "Data").is_dir():
        compress_release.optimize_assets(release / "Data", profile=compress)
    (release / "icon.png").write_bytes(icon)
    launcher = release / f"{slug_of(title)}.desktop"
    launcher.write_text(desktop_entry(title), encoding="utf-8")
    launcher.chmod(0o755)  # desktops launch only the entries they are told to trust
    check_clean(release)
    return release


def assemble_macos(game_dir, data_dir, app, exe, title, icon, compress="none", include_saves=False):
    """Builds the macOS bundle `app` (<title>.app): Contents/Info.plist, Contents/MacOS/Game and
    Contents/Resources with Game.ini, Data (or the archives), icon.png and the documents. An
    earlier bundle of the same name is replaced. Returns `app`."""
    app = Path(app)
    game_dir = prepare_release_dir(app, game_dir)
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    resources = contents / "Resources"
    resources.mkdir()
    copy_executable(exe, contents / "MacOS" / "Game")
    copy_game_files(game_dir, data_dir, resources, include_saves)
    if compress != "none" and (resources / "Data").is_dir():
        compress_release.optimize_assets(resources / "Data", profile=compress)
    (resources / "icon.png").write_bytes(icon)
    (contents / "Info.plist").write_text(info_plist(title), encoding="utf-8")
    check_clean(resources)
    check_clean(contents / "MacOS")
    return app


def icon_png(exe_path):
    """(PNG bytes, what `exe_path` carries as its icon) for a Linux or macOS release: the game's
    own icon, at the largest size it holds, else the generic EasyWolf icon. `exe_path` is the
    game's Game.exe or None."""
    found = pe_icon.load_icon(exe_path)
    if found.kind == pe_icon.CUSTOM:
        return icon_image.encode_png(found.image), found
    import make_android_icon

    size = make_android_icon.ICO_SIZES[-1]
    generic = make_android_icon.on_background(make_android_icon.render(make_android_icon.ART, size))
    return icon_image.encode_png(generic), found


def build_native(target_dir, icon=None):
    """Builds wolf-desktop for the machine that runs this (release, no cross-compiling) and
    returns the path of the executable. Raises `BuildError` when cargo fails. The icon of a
    Linux or macOS release is a file beside the executable, so `icon` is not used."""
    command = ["cargo", "build", "--release", "-p", "wolf-desktop", "--target-dir", str(target_dir)]
    print("+ " + " ".join(command), flush=True)
    try:
        failed = subprocess.run(command, cwd=ROOT).returncode != 0
    except OSError as error:
        raise build_windows.BuildError(f"cargo could not run ({error.strerror})") from error
    if failed:
        raise build_windows.BuildError("the build failed")
    return Path(target_dir) / "release" / "wolf-desktop"


PLATFORMS = ("windows", "linux", "macos")


def default_build(platform):
    """The build function of `platform`: the Windows cross-build, else the native build."""
    if platform == "windows":
        return build_windows.cross_build
    if platform in PLATFORMS:
        return build_native
    raise ValueError(f"unknown platform {platform!r} (one of {', '.join(PLATFORMS)})")


def read_title(game_dir, data_dir):
    """The title of the game, from its Game.dat; None when it cannot be read."""
    return package_apk.read_game_title(data_dir if data_dir is not None else game_dir)


def package(game, out_dir, target_dir, build=None, title_of=read_title, platform="windows", compress="none",
            include_saves=False):
    """Packages the game at `game` for `platform`; returns the release folder (the .app
    bundle for macos). `build(target_dir, icon=<.ico>)` makes the Windows executable,
    `build(target_dir)` the others'; by default `default_build(platform)`."""
    default = default_build(platform)  # refuses an unknown platform
    build = build or default
    game_dir, data_dir = resolve_game(game)
    title = package_apk.normalize_title(title_of(game_dir, data_dir) or "")
    name = safe_folder_name(title, safe_folder_name(game_dir.name, "Game"))
    print(f"Game:        {game_dir}")
    print(f"Title:       {name} ({'Game.dat' if title else 'folder name'})")
    print(f"Platform:    {platform}")
    if compress != "none":
        print(f"Compress:    {compress}")
    game_exe = package_apk.find_game_exe(game_dir)

    if platform == "windows":
        with tempfile.TemporaryDirectory(prefix="easywolf-icon-") as work:
            ico = Path(work) / "game.ico"
            found = pe_icon.save_ico(game_exe, ico)
            print_icon(found)
            exe = build(target_dir, icon=ico)
        release = assemble_release(game_dir, data_dir, Path(out_dir) / name, exe, compress=compress,
                                   include_saves=include_saves)
    else:
        png, found = icon_png(game_exe)
        print_icon(found)
        exe = build(target_dir)
        if platform == "linux":
            release = assemble_linux(game_dir, data_dir, Path(out_dir) / name, exe, name, png, compress=compress,
                                     include_saves=include_saves)
        else:
            release = assemble_macos(game_dir, data_dir, Path(out_dir) / f"{name}.app", exe, name, png,
                                     compress=compress, include_saves=include_saves)

    print(f"\nRelease: {release}")
    for entry in sorted(release.iterdir()):
        size = "" if entry.is_dir() else f"  ({entry.stat().st_size} bytes)"
        print(f"  {entry.name}{'/' if entry.is_dir() else ''}{size}")
    return release


def find_template_file(folder, platform):
    """The released template of `platform` in `folder` (easywolf-windows-<arch>.exe,
    easywolf-linux-<arch>, easywolf-macos-universal.zip); x86_64 first. ValueError when none."""
    patterns = {
        "windows": "easywolf-windows-*.exe",
        "linux": "easywolf-linux-*",
        "macos": "easywolf-macos-*.zip",
    }
    found = sorted(path for path in Path(folder).glob(patterns[platform]) if path.is_file())
    found.sort(key=lambda path: "x86_64" not in path.name)  # stable: x86_64 ahead
    if not found:
        raise ValueError(f"{folder} holds no {platform} template ({patterns[platform]})")
    return found[0]


def macos_engine(template, work):
    """The engine executable of the macOS template zip `template`, extracted into `work`: the
    file in a Contents/MacOS/ folder, else a top-level Game, wolf-desktop or easywolf."""
    with zipfile.ZipFile(template) as archive:
        files = [info for info in archive.infolist() if not info.is_dir()]
        chosen = next((i for i in files if "/Contents/MacOS/" in "/" + i.filename), None)
        if chosen is None:
            chosen = next((i for i in files if i.filename in ("Game", "wolf-desktop", "easywolf")), None)
        if chosen is None:
            raise ValueError(f"{template} holds no engine executable (Contents/MacOS/<name>)")
        exe = Path(work) / "Game"
        exe.write_bytes(archive.read(chosen))
    return exe


def check_template(template):
    """Raises ValueError unless `template` exists."""
    if not Path(template).exists():
        raise ValueError(f"the template {template} was not found")


def package_prebuilt(game, out_dir, platform="windows", template=None, wolf_desktop=None,
                     compress="none", title_of=read_title, run=subprocess.run, include_saves=False):
    """Packages the game at `game` for `platform` from a released template; nothing is built.
    With wolf-desktop and a template folder (or none) `wolf-desktop --pack` does it; with a
    template file the folder is assembled here. Returns the release folder (or `out_dir` when
    wolf-desktop made it). ValueError (PrebuiltError) when it cannot go on."""
    if platform not in PLATFORMS:
        raise ValueError(f"unknown platform {platform!r} (one of {', '.join(PLATFORMS)})")
    if template is not None:
        check_template(template)
    template_is_file = template is not None and Path(template).is_file()
    game_dir, data_dir = resolve_game(game)
    out_dir = Path(out_dir)

    if not template_is_file:
        found = package_apk.find_wolf_desktop(wolf_desktop)
        if found is not None:
            print(f"Game:        {game_dir}")
            print(f"Platform:    {platform}")
            print(f"Template:    {template if template is not None else 'wolf-desktop template cache'}")
            out_dir.mkdir(parents=True, exist_ok=True)
            command = package_apk.pack_command(found, game_dir, platform, out_dir, template, compress,
                                               include_saves)
            package_apk.run_pack(command, run=run)
            return out_dir
        if template is None:
            package_apk.require_wolf_desktop(None, "a desktop release without --template")
        template_file = find_template_file(template, platform)
    else:
        template_file = Path(template)

    title = package_apk.normalize_title(title_of(game_dir, data_dir) or "")
    name = safe_folder_name(title, safe_folder_name(game_dir.name, "Game"))
    print(f"Game:        {game_dir}")
    print(f"Title:       {name} ({'Game.dat' if title else 'folder name'})")
    print(f"Platform:    {platform}")
    print(f"Template:    {template_file}")
    if compress != "none":
        print(f"Compress:    {compress}")
    game_exe = package_apk.find_game_exe(game_dir)

    with tempfile.TemporaryDirectory(prefix="easywolf-template-") as work:
        if platform == "windows":
            print("Icon:        the template's own (the game's is injected by wolf-desktop --pack)")
            release = assemble_release(game_dir, data_dir, out_dir / name, template_file, compress=compress,
                                       include_saves=include_saves)
        else:
            png, found_icon = icon_png(game_exe)
            print_icon(found_icon)
            if platform == "linux":
                release = assemble_linux(game_dir, data_dir, out_dir / name, template_file, name, png,
                                         compress=compress, include_saves=include_saves)
            else:
                exe = macos_engine(template_file, work)
                release = assemble_macos(game_dir, data_dir, out_dir / f"{name}.app", exe, name, png,
                                         compress=compress, include_saves=include_saves)
    print(f"\nRelease: {release}")
    return release


def print_icon(found):
    if found.kind == pe_icon.CUSTOM:
        print(f"Icon:        {found.detail}")
    else:
        print(f"Icon:        generic EasyWolf icon ({found.detail})")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--game", required=True, type=Path, help="the game's folder (or its Data folder)")
    parser.add_argument("--out-dir", type=Path, default=Path("dist") / "desktop")
    parser.add_argument("--platform", choices=PLATFORMS, default="windows",
                        help="windows: Game.exe folder (cross-built); linux: standalone folder; "
                             "macos: .app bundle (linux and macos are built natively)")
    parser.add_argument("--compress", choices=compress_release.PROFILES, default="none",
                        help="asset compression profile: none (default), lossless (oxipng), balanced, or lossy")
    parser.add_argument("--target-dir", type=Path,
                        help="cargo target folder (default: target/windows for windows, target)")
    parser.add_argument("--prebuilt", action="store_true",
                        help="package from a released template instead of building (no cargo, "
                             "build_windows.py or llvm-rc); see --template and --wolf-desktop")
    parser.add_argument("--template", type=Path,
                        help="a released template file (.exe, Linux binary, macOS .zip) or a folder "
                             "holding them (implies --prebuilt; default: wolf-desktop's template cache)")
    parser.add_argument("--wolf-desktop", type=Path,
                        help="the wolf-desktop executable that repacks the template (default: the "
                             "PATH's, else target/release/wolf-desktop)")
    parser.add_argument("--include-saves", action="store_true", default=release_files.asked(),
                        help=release_files.HELP)
    args = parser.parse_args(argv)
    out_dir = args.out_dir if args.out_dir.is_absolute() else ROOT / args.out_dir
    if not str(args.game):
        print("error: no game given (the recipe takes GAME, or EASYWOLF_DATA_DIR)", file=sys.stderr)
        return 1
    if args.prebuilt or args.template:
        try:
            package_prebuilt(args.game, out_dir, platform=args.platform, template=args.template,
                             wolf_desktop=args.wolf_desktop, compress=args.compress,
                             include_saves=args.include_saves)
        except (ValueError, OSError, zipfile.BadZipFile) as error:
            print(f"error: {error}", file=sys.stderr)
            return 1
        return 0
    target_dir = args.target_dir or (ROOT / "target" / "windows" if args.platform == "windows" else ROOT / "target")
    try:
        package(args.game, out_dir, target_dir, platform=args.platform, compress=args.compress,
                include_saves=args.include_saves)
    except (ValueError, build_windows.BuildError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
