#!/usr/bin/env python3
"""CI's `android-check` job on this machine.

    python3 tools/android_check.py            run it
    python3 tools/android_check.py --needed   read changed paths on stdin and say whether to run it

`--needed` exits 0 to run and 10 to skip, after one line saying why. The check is needed when a
changed path belongs to wolf-android or to a workspace crate it uses, or to what builds them all.
The NDK is the one `ANDROID_NDK_HOME` or `ANDROID_NDK_ROOT` names, else the newest under
`ANDROID_HOME/ndk`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PACKAGE = "wolf-android"
TARGET = "aarch64-linux-android"
API = 24
SKIP = 10
# Files that change what every crate builds to, and this check itself.
GLOBAL = (
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "clippy.toml",
    ".github/workflows/ci.yml",
    "tools/android_check.py",
)
# What ci.yml's android-check job runs, in its order.
COMMANDS = (
    ["cargo", "clippy", "-p", PACKAGE, "--target", TARGET, "--all-targets", "--", "-D", "warnings"],
    ["cargo", "test", "-p", PACKAGE],
)


def crate_dirs(metadata: dict) -> set[str]:
    """The folders, relative to the workspace, of wolf-android and the workspace crates it uses."""
    root = Path(metadata["workspace_root"])
    packages = {package["name"]: package for package in metadata["packages"]}
    seen: set[str] = set()
    pending = [PACKAGE]
    while pending:
        name = pending.pop()
        if name in seen or name not in packages:
            continue
        seen.add(name)
        pending.extend(dep["name"] for dep in packages[name]["dependencies"] if dep.get("path"))
    return {Path(packages[name]["manifest_path"]).parent.relative_to(root).as_posix() for name in seen}


def touches(changed: list[str], dirs: set[str]) -> bool:
    return any(path in GLOBAL or any(path.startswith(f"{d}/") for d in dirs) for path in changed)


def _version(folder: Path) -> list[int]:
    return [int(part) if part.isdigit() else 0 for part in folder.name.split("-")[0].split(".")]


def find_ndk(env: dict[str, str]) -> Path | None:
    for name in ("ANDROID_NDK_HOME", "ANDROID_NDK_ROOT"):
        if env.get(name) and Path(env[name]).is_dir():
            return Path(env[name])
    home = env.get("ANDROID_HOME")
    if not home or not (Path(home) / "ndk").is_dir():
        return None
    versions = [folder for folder in (Path(home) / "ndk").iterdir() if folder.is_dir()]
    return max(versions, key=_version, default=None)


def toolchain_env(ndk: Path, env: dict[str, str], windows: bool) -> dict[str, str]:
    """`env` with the C toolchain pointed at the NDK, as the CI job points it."""
    prebuilt = sorted((ndk / "toolchains" / "llvm" / "prebuilt").glob("*"))
    if not prebuilt:
        raise SystemExit(f"android-check: no LLVM toolchain under {ndk}")
    tools = prebuilt[0] / "bin"
    script, exe = (".cmd", ".exe") if windows else ("", "")
    return {
        **env,
        "PATH": f"{tools}{os.pathsep}{env.get('PATH', '')}",
        "CC_aarch64_linux_android": str(tools / f"{TARGET}{API}-clang{script}"),
        "CXX_aarch64_linux_android": str(tools / f"{TARGET}{API}-clang++{script}"),
        "AR_aarch64_linux_android": str(tools / f"llvm-ar{exe}"),
        "ANDROID_NDK_ROOT": str(ndk),
        "ANDROID_NDK_HOME": str(ndk),
    }


def cargo_metadata() -> dict:
    output = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    return json.loads(output)


def main(argv: list[str]) -> int:
    env = dict(os.environ)
    if argv == ["--needed"]:
        changed = [line.strip() for line in sys.stdin if line.strip()]
        if not touches(changed, crate_dirs(cargo_metadata())):
            print(f"android-check: skipped, no change to {PACKAGE} or a crate it uses", file=sys.stderr)
            return SKIP
        if find_ndk(env) is None:
            print("android-check: SKIPPED, no Android NDK (set ANDROID_HOME); CI will run it", file=sys.stderr)
            return SKIP
        return 0
    if argv:
        print(__doc__, file=sys.stderr)
        return 2
    ndk = find_ndk(env)
    if ndk is None:
        print("android-check: no Android NDK; set ANDROID_HOME to an SDK that has one", file=sys.stderr)
        return 1
    env = toolchain_env(ndk, env, os.name == "nt")
    for command in COMMANDS:
        print("+ " + " ".join(command), flush=True)
        status = subprocess.run(command, cwd=ROOT, env=env).returncode
        if status:
            return status
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
