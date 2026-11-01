#!/usr/bin/env python3
"""
tools/build_windows.py

Cross-builds the Windows desktop player from WSL (or any Linux with the Windows
drive mounted) and packs a test folder for trying the pacing switches:

    dist/windows/EASYWolf-desktop-test/
        wolf-desktop.exe     release build, static CRT
        soundfont.sf2        for MIDI music
        README.txt
        play-*.bat           one per switch combination, each logging to logs\\

The build uses rust-lld as the linker (no Windows machine, no link.exe), and
reads the MSVC libraries and the Windows SDK from the Windows drive, where Visual
Studio put them:

    /mnt/c/Program Files/Microsoft Visual Studio/<year>/<edition>/VC/Tools/MSVC/<ver>
    /mnt/c/Program Files (x86)/Windows Kits/10/{Lib,Include}/<ver>

The C dependencies (the MP3 decoder) need a compiler and a librarian: clang
invoked as `clang-cl` runs in cl mode, and llvm-lib invoked as `lib.exe` is the
librarian, so both are linked under those names in a temp folder.

The repository is not modified: the build is --locked, and its output goes to
target/windows (git-ignored) and dist/ (git-ignored).

With `--icon game.ico` the icon is compiled into the executable's resources: a one-line
resource script (`1 ICON "game.ico"`) goes through llvm-rc into a .res file, and the build
passes it to the linker (`-Clink-arg=...`, through `cargo rustc`, so only wolf-desktop is
linked again, not its dependencies recompiled). The executable then shows the icon in
Explorer, the taskbar and Alt-Tab. tools/package_desktop.py uses this to give a packaged
game its own Game.exe icon.

Usage:
    python3 tools/build_windows.py [--out-dir dist/windows] [--target-dir DIR] [--check]
        [--icon FILE.ico]

    --check   run clippy for the Windows target instead of building a package
    --icon    link FILE.ico into wolf-desktop.exe as its icon (needs llvm-rc)
"""

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
PACKAGE_NAME = "EASYWolf-desktop-test"
DRIVE_ROOTS = [Path("/mnt/c/Program Files"), Path("/mnt/c/Program Files (x86)")]
SDK_ROOT = Path("/mnt/c/Program Files (x86)")
DEFAULT_GAME = r"C:\Users\user\Downloads\MadFather208"
SOUNDFONT = ROOT / "crates" / "wolf-web" / "assets" / "soundfont.sf2"
RUSTFLAGS = "-Ctarget-feature=+crt-static -Clinker-flavor=lld-link"

# (batch file name, wolf-desktop flags, what it tests)
VARIANTS = [
    ("play-default", [], "Today's behaviour, plus the pacing log."),
    (
        "play-fifo-l1",
        ["--present-mode", "fifo", "--frame-latency", "1"],
        "Fifo present mode, one frame of GPU queue.",
    ),
    ("play-mailbox", ["--present-mode", "mailbox"], "Mailbox present mode."),
    (
        "play-vsync-ticks",
        ["--tick-source", "vsync"],
        "Ticks locked to presented frames (needs a refresh rate that is a whole multiple of 60).",
    ),
    (
        "play-precise-timer",
        ["--timer", "precise", "--spin-ms", "2"],
        "1 ms timer resolution, and spinning the last 2 ms before each tick.",
    ),
    (
        "play-all-on",
        ["--tick-source", "vsync", "--timer", "precise", "--frame-latency", "1"],
        "Vsync ticks, precise timer and one frame of GPU queue together.",
    ),
    (
        "play-nearest",
        ["--scale-filter", "nearest"],
        "Nearest-neighbour scaling. This is the default filter, so it should look "
        "and feel like play-default; it is the control for a linear-filter run.",
    ),
]


class BuildError(Exception):
    """Something the builder needs is missing; the message says what to do."""


def version_key(name):
    """(14, 43, 34808) for '14.43.34808'; None when it is not a version."""
    parts = name.split(".")
    if parts and all(part.isdigit() for part in parts):
        return tuple(int(part) for part in parts)
    return None


def find_msvc(roots):
    """The newest MSVC toolset folder with its x64 libraries and headers."""
    found = []
    for root in roots:
        pattern = "Microsoft Visual Studio/*/*/VC/Tools/MSVC/*"
        for tools in Path(root).glob(pattern):
            key = version_key(tools.name)
            if key and (tools / "lib" / "x64").is_dir() and (tools / "include").is_dir():
                found.append((key, tools))
    if not found:
        searched = ", ".join(str(root) for root in roots)
        raise BuildError(
            "no MSVC toolset found. Install Visual Studio (or the Build Tools) with the "
            '"Desktop development with C++" workload. Looked for '
            f"Microsoft Visual Studio/*/*/VC/Tools/MSVC/<version> under: {searched}"
        )
    return max(found)[1]


def find_sdk(root):
    """(Windows Kits/10 folder, version) of the newest SDK with x64 libraries and headers."""
    kits = Path(root) / "Windows Kits" / "10"
    found = []
    for lib in (kits / "Lib").glob("*"):
        key = version_key(lib.name)
        if not key:
            continue
        have_libs = (lib / "um" / "x64").is_dir() and (lib / "ucrt" / "x64").is_dir()
        include = kits / "Include" / lib.name
        have_headers = all((include / part).is_dir() for part in ("um", "ucrt", "shared"))
        if have_libs and have_headers:
            found.append((key, lib.name))
    if not found:
        raise BuildError(
            "no Windows SDK found. Install the Windows 10/11 SDK with Visual Studio. "
            f"Looked for Lib/<version>/{{um,ucrt}}/x64 and Include/<version>/{{um,ucrt,shared}} "
            f"under: {kits}"
        )
    return kits, max(found)[1]


def lib_and_include(msvc, kits, version):
    """The LIB and INCLUDE values (';' separated) for clang-cl and lld-link."""
    lib = [
        msvc / "lib" / "x64",
        kits / "Lib" / version / "um" / "x64",
        kits / "Lib" / version / "ucrt" / "x64",
    ]
    include = [msvc / "include"] + [
        kits / "Include" / version / part
        for part in ("ucrt", "um", "shared", "winrt")
        if (kits / "Include" / version / part).is_dir()
    ]
    return ";".join(map(str, lib)), ";".join(map(str, include))


def newest_tool(base, dirs):
    """The highest-numbered `base-N` in `dirs` (else plain `base`), or None."""
    pattern = re.compile(rf"^{re.escape(base)}(?:-(\d+))?$")
    best = None
    for directory in dirs:
        directory = Path(directory)
        if not directory.is_dir():
            continue
        for entry in directory.iterdir():
            match = pattern.match(entry.name)
            if match:
                rank = int(match.group(1)) if match.group(1) else -1
                if best is None or rank > best[0]:
                    best = (rank, entry)
    return best[1] if best else None


def make_shims(directory, clang, archiver):
    """Links `clang-cl` -> clang and `lib.exe` -> llvm-lib in `directory`."""
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    made = []
    for name, tool in (("clang-cl", clang), ("lib.exe", archiver)):
        link = directory / name
        if link.is_symlink() or link.exists():
            link.unlink()
        link.symlink_to(Path(tool).resolve())
        made.append(link)
    return tuple(made)


def find_llvm_rc():
    """The newest llvm-rc (`llvm-rc-18`, `llvm-rc`, ...) on PATH or in /usr/bin."""
    path = os.environ.get("PATH", "").split(os.pathsep)
    found = newest_tool("llvm-rc", path + ["/usr/bin", "/usr/local/bin"])
    if found is None:
        raise BuildError("llvm-rc not found: sudo apt install llvm (it compiles the icon resource).")
    return found


def rc_text(icon_name):
    """The resource script that makes `icon_name` the executable's icon: a lone ICON
    resource with the lowest id, which Windows shows for the file."""
    return f'1 ICON "{icon_name}"\r\n'


def compile_icon_resource(icon, resource_dir, llvm_rc=None):
    """Compiles the .ico file `icon` into a .res file in `resource_dir` and returns its path.

    The file is named after the icon's content (game-<8 hex digits>.res): cargo remembers
    the link argument, not the file behind it, so a different icon must be a different
    path to be linked again, and the same icon the same path to be linked only once."""
    icon = Path(icon)
    try:
        data = icon.read_bytes()
    except OSError as error:
        raise BuildError(f"icon {icon} not readable ({error.strerror})") from error
    if len(data) < 6 or data[:4] != b"\0\0\1\0":
        raise BuildError(f"{icon} is not a Windows .ico file")
    resource = Path(resource_dir) / f"game-{hashlib.sha256(data).hexdigest()[:8]}.res"
    if re.search(r"\s", str(resource)):
        raise BuildError(f"the resource path {resource} has a space; use a --target-dir without one")
    if resource.is_file():
        return resource
    llvm_rc = llvm_rc or find_llvm_rc()
    with tempfile.TemporaryDirectory(prefix="easywolf-rc-") as work:
        work = Path(work)
        (work / "game.ico").write_bytes(data)
        (work / "game.rc").write_bytes(rc_text("game.ico").encode("ascii"))
        out = work / "game.res"
        result = subprocess.run(
            [str(llvm_rc), "game.rc", "/fo", "game.res"], cwd=work, capture_output=True, text=True
        )
        if result.returncode != 0 or not out.is_file():
            raise BuildError(f"{Path(llvm_rc).name} failed: {(result.stderr or result.stdout).strip()}")
        Path(resource_dir).mkdir(parents=True, exist_ok=True)
        shutil.copy2(out, resource)
    return resource


def cargo_command(check, target_dir, linker, cc, lib, lib_dirs, include_dirs, resource=None):
    """The cargo command line and the environment it needs on top of ours. With `resource`
    (a .res file) the build is `cargo rustc` and the linker gets the file as an input."""
    if check:
        command = [
            "cargo", "clippy", "--locked", "-p", "wolf-desktop", "--target", TARGET,
            "--", "-D", "warnings",
        ]
    elif resource is not None:
        command = [
            "cargo", "rustc", "--release", "--locked",
            "-p", "wolf-desktop", "--bin", "wolf-desktop", "--target", TARGET,
            "--", f"-Clink-arg={resource}",
        ]
    else:
        command = [
            "cargo", "build", "--release", "--locked",
            "-p", "wolf-desktop", "--target", TARGET,
        ]
    triple = TARGET.upper().replace("-", "_")
    env = {
        "RUSTFLAGS": RUSTFLAGS,
        "CARGO_TARGET_DIR": str(target_dir),
        f"CARGO_TARGET_{triple}_LINKER": str(linker),
        f"CC_{TARGET.replace('-', '_')}": str(cc),
        f"CXX_{TARGET.replace('-', '_')}": str(cc),
        f"AR_{TARGET.replace('-', '_')}": str(lib),
        "LIB": lib_dirs,
        "INCLUDE": include_dirs,
    }
    return command, env


def bat_text(name, flags, note):
    """The batch file of one variant (with plain line breaks)."""
    arguments = " ".join(flags)
    arguments = f"{arguments} " if arguments else ""
    lines = [
        "@echo off",
        "setlocal",
        f"rem {note}",
        "rem Set GAME first to play another folder: set GAME=D:\\Games\\Other",
        f'if "%GAME%"=="" set "GAME={DEFAULT_GAME}"',
        'set "EASYWOLF_SOUNDFONT=%~dp0soundfont.sf2"',
        'if not exist "%~dp0logs" mkdir "%~dp0logs"',
        "for /f %%i in ('powershell -NoProfile -Command \"Get-Date -Format yyyyMMdd-HHmmss\"') "
        'do set "STAMP=%%i"',
        f'"%~dp0wolf-desktop.exe" {arguments}--pacing-log "%~dp0logs\\{name}-%STAMP%.csv" "%GAME%"',
        "if errorlevel 1 pause",
        "endlocal",
        "",
    ]
    return "\n".join(lines)


def write_bat(path, name, flags, note):
    """Writes the batch file with CRLF line endings, as cmd.exe wants."""
    text = bat_text(name, flags, note).replace("\n", "\r\n")
    Path(path).write_bytes(text.encode("utf-8"))


def readme_text():
    rows = "\n".join(f"  {name}.bat\n      {note}" for name, _flags, note in VARIANTS)
    return f"""EASYWolf desktop - pacing test package
======================================

No game is included. The batch files play {DEFAULT_GAME} by default; to play another
folder, open a Command Prompt here and run:

    set GAME=D:\\Games\\Other
    play-default.bat

Each batch file starts wolf-desktop.exe with a different combination of the
presentation and pacing switches (run `wolf-desktop.exe --help` for all of them) and
writes a log to the logs folder next to this file:

    logs\\<name>-<date>-<time>.csv            one row per presented frame
    logs\\<name>-<date>-<time>.csv.summary.txt   the display facts and the statistics

The summary is also printed to the console when the game is closed. Close the game
with its window's close button (not by killing the console) so the summary is written.

How to test
-----------
Play the same stretch of the game (walk around one map for a minute) with each batch
file, say how each one feels compared with the real Game.exe, and send back the
.summary.txt files (and the .csv files if asked). Press F1 in the game to see the
live pacing line under the frame rate.

The variants
------------
{rows}
"""


def assemble_package(dist_dir, exe, soundfont):
    """Builds dist_dir/EASYWolf-desktop-test from the exe and the SoundFont."""
    folder = Path(dist_dir) / PACKAGE_NAME
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir(parents=True)
    shutil.copy2(exe, folder / "wolf-desktop.exe")
    shutil.copy2(soundfont, folder / "soundfont.sf2")
    (folder / "README.txt").write_bytes(readme_text().replace("\n", "\r\n").encode("utf-8"))
    for name, flags, note in VARIANTS:
        write_bat(folder / f"{name}.bat", name, flags, note)
    return folder


def run_output(command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def rust_lld():
    verbose = run_output(["rustc", "-vV"])
    host = re.search(r"^host: (\S+)", verbose, re.MULTILINE).group(1)
    sysroot = run_output(["rustc", "--print", "sysroot"]).strip()
    linker = Path(sysroot) / "lib" / "rustlib" / host / "bin" / "rust-lld"
    if not linker.is_file():
        raise BuildError(
            f"rust-lld not found at {linker}; update the toolchain (rustup update)."
        )
    return linker


def require_target():
    installed = run_output(["rustup", "target", "list", "--installed"]).split()
    if TARGET not in installed:
        raise BuildError(f"the Rust target is missing: rustup target add {TARGET}")


def find_compilers():
    path = os.environ.get("PATH", "").split(os.pathsep)
    dirs = path + ["/usr/bin", "/usr/local/bin"]
    clang = newest_tool("clang", dirs)
    archiver = newest_tool("llvm-lib", dirs)
    if clang is None:
        raise BuildError("clang not found: sudo apt install clang (it compiles the C dependencies).")
    if archiver is None:
        raise BuildError("llvm-lib not found: sudo apt install llvm (it is the librarian).")
    return clang, archiver


def cross_build(target_dir, check=False, icon=None):
    """Builds wolf-desktop for Windows (or, with `check`, runs clippy for it) and returns the
    path of the release executable. `icon` is an .ico file to link in as its icon. Raises
    `BuildError` for anything missing or failed."""
    require_target()
    resource = None
    if icon is not None:
        if check:
            raise BuildError("--icon has no effect with --check (clippy links nothing)")
        resource = compile_icon_resource(icon, Path(target_dir) / "resources")
        print(f"Icon:        {icon} -> {resource}")
    msvc = find_msvc(DRIVE_ROOTS)
    kits, sdk_version = find_sdk(SDK_ROOT)
    print(f"MSVC:        {msvc}")
    print(f"Windows SDK: {kits} ({sdk_version})")
    lib_dirs, include_dirs = lib_and_include(msvc, kits, sdk_version)
    print(f"LIB:         {lib_dirs}")
    print(f"INCLUDE:     {include_dirs}")
    clang, archiver = find_compilers()
    shim_dir = Path(tempfile.gettempdir()) / f"easywolf-windows-shims-{os.getuid()}"
    cc, lib = make_shims(shim_dir, clang, archiver)
    print(f"clang-cl:    {cc} -> {clang}")
    print(f"lib.exe:     {lib} -> {archiver}")
    command, extra = cargo_command(
        check, target_dir, rust_lld(), cc, lib, lib_dirs, include_dirs, resource
    )
    print("+ " + " ".join(command), flush=True)
    if subprocess.run(command, cwd=ROOT, env={**os.environ, **extra}).returncode != 0:
        raise BuildError("the build failed")
    return Path(target_dir) / TARGET / "release" / "wolf-desktop.exe"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out-dir", type=Path, default=ROOT / "dist" / "windows")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target" / "windows")
    parser.add_argument("--check", action="store_true", help="clippy for the target, no package")
    parser.add_argument("--icon", type=Path, help="an .ico file to link in as the exe's icon")
    args = parser.parse_args()
    try:
        exe = cross_build(args.target_dir, args.check, args.icon)
    except BuildError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    if args.check:
        return 0
    folder = assemble_package(args.out_dir, exe, SOUNDFONT)
    print(f"\nPackage: {folder}")
    for entry in sorted(folder.iterdir()):
        print(f"  {entry.name}  ({entry.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
