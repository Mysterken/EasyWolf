#!/usr/bin/env python3
"""
tools/docker_pack.py

The entry point of the packager image (ghcr.io/mysterken/easywolf/easywolf-pack): packages the
game in the mounted folder for one target, with no Rust or Python on the host.

    docker run --rm -v "$(pwd)":/game ghcr.io/mysterken/easywolf/easywolf-pack --target web --output dist/

    --target web      the browser client and its PWA shell (crates/wolf-web/build.sh)
    --target linux    a standalone Linux folder (tools/package_desktop.py --platform linux)
    --target android  an APK with the game inside (`wolf-desktop --pack`)

The game is the mounted /game: the folder that holds Data/ (or the Data.wolf archive), or its
Data folder. --output is relative to it, so the result lands on the host beside the game; what is
written is handed to the owner of /game, not left to root.

web and linux compile the engine in the container; the Rust libraries are downloaded from
crates.io then. android compiles nothing and needs no Android SDK: it puts the game into
easywolf-android.apk of the EasyWolf release of the image's own version, downloaded from GitHub
on the first package (checked against the release's SHA256SUMS.txt and kept in /cache).
--release-tag takes another release, and says so; --template-dir takes the files from a folder.

The APK is signed with --android-key (a P-256 PEM key). Without one, a key is made on the first
package and kept in signing-key/ in the game's folder: later builds need that same key to install
over the earlier ones.

Windows and macOS packages are not made here: the Windows build needs the MSVC libraries of a
Windows install, and a macOS bundle can only be built on a Mac (see tools/package_desktop.py).

Usage:
    python3 tools/docker_pack.py --target {web,linux,android} [--game /game] [--output dist/]
        [--soundfont FILE] [--android-key PEM] [--release-tag TAG | --template-dir DIR]
"""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import release_files  # noqa: E402
DEFAULT_GAME = Path("/game")
DEFAULT_OUTPUT = Path("dist")
TARGETS = ("web", "linux", "android")
# Where the automatic Android key is kept, below the game's folder.
KEY_DIR = "signing-key"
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
    # Variables the commands get, over the environment's.
    env: dict[str, str] = field(default_factory=dict)
    # (link, folder): `link` is made to point to `folder` for the length of the run.
    link: tuple[Path, Path] | None = None
    # (folder, file): the one APK the commands leave in `folder` becomes `file`.
    collect: tuple[Path, Path] | None = None
    # The folder the signing key is kept in, handed to the game's owner too.
    key_dir: Path | None = None
    # Said before the commands run.
    notes: tuple[str, ...] = ()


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


def image_version(root: Path = ROOT) -> str:
    """The version of the programs this tree builds: the workspace's, which every crate reads."""
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    version = manifest.get("workspace", {}).get("package", {}).get("version")
    if not version:
        raise PackError("Cargo.toml names no version in [workspace.package]")
    return version


def android_plan(game: Path, data: Path, output: Path, soundfont: Path | None, root: Path,
                 android_key: Path | None, release_tag: str | None, template_dir: Path | None,
                 env: dict[str, str], include_saves: bool = False) -> Plan:
    """The steps for `--target android`: `wolf-desktop --pack` on the released app."""
    android_key = android_key or (Path(env["EASYWOLF_ANDROID_KEY"]) if env.get("EASYWOLF_ANDROID_KEY") else None)
    if android_key is None and env.get("CARGO_APK_RELEASE_KEYSTORE"):
        raise PackError("CARGO_APK_RELEASE_KEYSTORE is no longer read: pass --android-key with a "
                        "P-256 key in PEM form (a Java keystore or an RSA key cannot sign here)")
    name = game.resolve().name or "game"
    # A mounted Data folder has no folder above it to name the game: it gets one.
    bare_data = data == game and not any(game.glob("*.wolf"))
    out = output / "android"
    link = None
    source = game
    if bare_data:
        source = Path(tempfile.gettempdir()) / f"easywolf-pack-{os.getpid()}" / name
        link = (source / "Data", game.resolve())
    command = ["wolf-desktop", "--pack", str(source), "--targets", "android",
               "--out", str(out / ".building")]
    notes = []
    version = image_version(root)
    template_dir = template_dir or (Path(env["EASYWOLF_TEMPLATE_DIR"]) if env.get("EASYWOLF_TEMPLATE_DIR") else None)
    if template_dir is not None:
        command += ["--template-dir", str(template_dir)]
        notes.append(f"note: the Android app is the one in {template_dir}; its version is not "
                     f"checked against this packager's ({version})")
    else:
        tag = release_tag or env.get("EASYWOLF_RELEASE_TAG") or f"v{version}"
        command += ["--release-tag", tag]
        if tag != f"v{version}":
            notes.append(f"note: the Android app comes from release {tag}, not from this "
                         f"packager's version ({version})")
    variables = {}
    key_dir = None
    if android_key is not None:
        command += ["--android-key", str(android_key)]
    elif bare_data:
        raise PackError("a Data folder mounted by itself has no place to keep the signing key "
                        "outside the game's files: mount the game's folder, or pass --android-key")
    else:
        key_dir = game / KEY_DIR
        variables["XDG_DATA_HOME"] = str(key_dir)
        notes.append(f"note: signing with the key in {key_dir}. Keep it, and do not share it: "
                     "a later build installs over this one only with the same key")
    if soundfont is not None:
        command += ["--soundfont", str(soundfont)]
    if include_saves:
        command.append("--include-saves")
    return Plan(commands=(tuple(command),), copy_from=None, copy_to=None, result=out,
                env=variables, link=link, collect=(out / ".building", out / f"{name}.apk"),
                key_dir=key_dir, notes=tuple(notes))


def plan(target: str, game: Path, output: Path, soundfont: Path | None = None, root: Path = ROOT,
         android_key: Path | None = None, release_tag: str | None = None,
         template_dir: Path | None = None, env: dict[str, str] | None = None,
         include_saves: bool = False) -> Plan:
    """The steps for `target`. `output` is already absolute."""
    if target in NOT_HERE:
        raise PackError(f"--target {target}: {NOT_HERE[target]}")
    if target not in TARGETS:
        raise PackError(f"unknown target {target!r}; one of {', '.join(TARGETS)}")
    data = game_data(game)
    py = sys.executable or "python3"
    saves = ("--include-saves",) if include_saves else ()
    if target == "web":
        build = str(root / "crates" / "wolf-web" / "build.sh")
        return Plan(
            commands=(("sh", build, str(data), *saves),),
            copy_from=root / "crates" / "wolf-web" / "dist",
            copy_to=output / "web",
            result=output / "web",
        )
    if target == "linux":
        out = output / "linux"
        return Plan(
            commands=((py, str(root / "tools" / "package_desktop.py"), "--game", str(game),
                       "--platform", "linux", "--out-dir", str(out), *saves),),
            copy_from=None, copy_to=None, result=out,
        )
    return android_plan(game, data, output, soundfont, root, android_key, release_tag,
                        template_dir, dict(os.environ) if env is None else env, include_saves)


def hand_over(path: Path, like: Path) -> None:
    """Gives `path` (a tree) to the owner of `like`, when this runs as root: the files of a
    container are root's, and the player cannot delete them from the host otherwise."""
    if not hasattr(os, "geteuid") or os.geteuid() != 0 or not path.exists():
        return
    st = like.stat()
    for entry in [path, *path.rglob("*")]:
        os.chown(entry, st.st_uid, st.st_gid, follow_symlinks=False)


def collect(folder: Path, target: Path) -> None:
    """Moves the one APK of `folder` to `target` and removes `folder`."""
    made = sorted(folder.glob("*.apk"))
    if len(made) != 1:
        raise PackError(f"the packager left {len(made)} APKs in {folder}")
    made[0].replace(target)
    shutil.rmtree(folder)


def run(plan_: Plan, game: Path, root: Path = ROOT) -> None:
    for note in plan_.notes:
        print(note, flush=True)
    if plan_.collect is not None and plan_.collect[0].exists():
        shutil.rmtree(plan_.collect[0])
    if plan_.link is not None:
        link, folder = plan_.link
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(folder, target_is_directory=True)
    try:
        for command in plan_.commands:
            print("+", " ".join(command), flush=True)
            subprocess.run(command, cwd=root, check=True, env={**os.environ, **plan_.env})
    finally:
        if plan_.link is not None:
            plan_.link[0].unlink()
            plan_.link[0].parent.rmdir()
        if plan_.key_dir is not None:
            hand_over(plan_.key_dir, game)
    if plan_.collect is not None:
        collect(*plan_.collect)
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
    parser.add_argument("--soundfont", type=Path,
                        help="a .sf2 to bundle when the game's folder has none (android)")
    parser.add_argument("--android-key", type=Path,
                        help="a P-256 PEM key to sign the APK with (android)")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--release-tag",
                        help="the EasyWolf release the Android app comes from (default: the image's)")
    source.add_argument("--template-dir", type=Path,
                        help="a folder holding easywolf-android.apk, instead of downloading (android)")
    parser.add_argument("--include-saves", action="store_true",
                        help="pack the save (.sav) files too, which are otherwise left out "
                             "(env: EASYWOLF_PACK_INCLUDE_SAVES)")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    def beside_game(path: Path | None) -> Path | None:
        return None if path is None else args.game / path  # an absolute path stays itself

    output = beside_game(args.output)
    try:
        steps = plan(args.target, args.game, output, beside_game(args.soundfont),
                     android_key=beside_game(args.android_key), release_tag=args.release_tag,
                     template_dir=beside_game(args.template_dir),
                     include_saves=args.include_saves or release_files.asked())
        run(steps, args.game)
    except PackError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    except subprocess.CalledProcessError as error:
        print(f"error: {' '.join(error.cmd[:2])} failed ({error.returncode})", file=sys.stderr)
        if "--release-tag" in error.cmd:
            tag = error.cmd[error.cmd.index("--release-tag") + 1]
            print(f"The Android app is downloaded from the GitHub release {tag}: that needs the "
                  "network, and a release that is not published yet has no files.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
