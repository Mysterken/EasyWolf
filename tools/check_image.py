#!/usr/bin/env python3
"""
tools/check_image.py

Keeps Google's Android SDK and NDK out of the published packager image (the last stage of the
Dockerfile).

    python3 tools/check_image.py                     the stages: none the last one is built
                                                     from may fetch or hold the SDK or NDK
    python3 tools/check_image.py --archive img.tar   the built image (`docker save`): no file of
                                                     the SDK or NDK in any layer
"""

import argparse
import re
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# What a stage that takes the SDK or NDK has in its instructions.
FORBIDDEN_TEXT = re.compile(r"dl\.google\.com|sdkmanager|ANDROID_(HOME|SDK|NDK)|\bNDK_HOME|openjdk")
# Folders and files of an SDK or NDK.
FORBIDDEN_FOLDERS = {"ndk", "ndk-bundle", "cmdline-tools", "build-tools", "platform-tools"}
FORBIDDEN_FILES = {"android.jar", "aapt", "aapt2", "adb", "zipalign", "apksigner", "apksigner.jar",
                   "d8.jar", "sdkmanager"}
FORBIDDEN_PATH = re.compile(r"(^|/)opt/android(/|$)|-linux-android(eabi)?\d*-clang(\+\+)?$")


def stages(text: str) -> list[tuple[str, set[str], str]]:
    """(name, the stages and images it is built from, its instructions) of each stage."""
    found = []
    for line in text.replace("\\\n", " ").splitlines():
        words = line.split()
        if not words or words[0].startswith("#"):
            continue
        if words[0].upper() == "FROM":
            args = [word for word in words[1:] if not word.startswith("--")]
            name = args[2] if len(args) == 3 and args[1].upper() == "AS" else str(len(found))
            found.append((name, {args[0]}, ""))
            continue
        if not found:
            continue
        name, sources, body = found[-1]
        sources |= set(re.findall(r"--(?:from|mount=type=bind,from)=([^\s,]+)", line))
        found[-1] = (name, sources, body + line + "\n")
    return found


def check_stages(text: str) -> list[str]:
    """What is wrong with the stages the published (last) image is built from."""
    found = stages(text)
    if not found:
        return ["the Dockerfile has no stage"]
    by_name = {name: (sources, body) for name, sources, body in found}
    pending, seen, problems = [found[-1][0]], set(), []
    while pending:
        name = pending.pop()
        if name in seen or name not in by_name:  # an image from a registry
            continue
        seen.add(name)
        sources, body = by_name[name]
        hit = FORBIDDEN_TEXT.search(body)
        if hit:
            problems.append(f"the published image is built from the stage {name!r}, "
                            f"which has {hit.group(0)!r}")
        pending.extend(sources)
    return problems


def is_forbidden(path: str) -> bool:
    parts = [part for part in path.split("/") if part not in ("", ".")]
    if not parts:
        return False
    return (parts[-1] in FORBIDDEN_FILES or not FORBIDDEN_FOLDERS.isdisjoint(parts)
            or FORBIDDEN_PATH.search("/".join(parts)) is not None)


def check_archive(path: Path) -> list[str]:
    """The SDK and NDK files of any layer of the image saved at `path`."""
    problems, layers = [], 0
    with tarfile.open(path) as image:
        for member in image:
            if not member.isfile():
                continue
            try:
                layer = tarfile.open(fileobj=image.extractfile(member), mode="r:*")
            except tarfile.ReadError:
                continue  # the manifest, a configuration
            with layer:
                names = layer.getnames()
            layers += 1
            problems.extend(f"{member.name}: {name}" for name in names if is_forbidden(name))
    if not layers:
        return [f"{path} holds no layer that could be read"]
    return problems


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[1])
    parser.add_argument("--archive", type=Path, help="an image written by `docker save`")
    args = parser.parse_args(argv)
    if args.archive:
        problems = check_archive(args.archive)
    else:
        problems = check_stages((ROOT / "Dockerfile").read_text(encoding="utf-8"))
    for problem in problems[:20]:
        print(f"error: {problem}", file=sys.stderr)
    if problems:
        print(f"error: {len(problems)} problems", file=sys.stderr)
        return 1
    print("OK: no Android SDK or NDK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
