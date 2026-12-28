#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt, the licences of what a release contains.

    python3 tools/third_party_notices.py OUTPUT

It lists the crates the released programs link (the desktop, web and Android
players, every target, without build and test dependencies) with the licence
files each crate ships, then the fonts and the SoundFont built into them.
"""

import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PROGRAMS = ("wolf-desktop", "wolf-web", "wolf-android")
PATTERNS = ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "UNLICENSE*")
# Slint is used under its royalty-free licence: its other texts do not apply.
SKIPPED = ("GPL-3.0-only.txt", "LicenseRef-Slint-Software-3.0.md")

ASSETS = """\
Misaki Gothic, the 8 x 8 bitmap font, by Num Kadoma (Little Limit)
https://littlelimit.net/misaki.htm

These fonts are free software.
Unlimited permission is granted to use, copy, and distribute them, with or
without modification, either commercially or noncommercially.
THESE FONTS ARE PROVIDED "AS IS" WITHOUT WARRANTY.

microGM, the SoundFont for MIDI music, by Bruno Lopez
https://musical-artifacts.com/artifacts/2529
Licensed under the WTFPL, version 2:
  0. You just DO WHAT THE FUCK YOU WANT TO.
"""

# The menu face, whose licence text travels with it.
MENU_FONT = ROOT / "crates" / "wolf-ui" / "fonts"

# For the crates that ship no licence file of their own.
STANDARD_TEXTS = """\
MIT: Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions: The above copyright notice and this
permission notice shall be included in all copies or substantial portions of the
Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR
OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.

BSD-2-Clause: Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:
1. Redistributions of source code must retain the above copyright notice, this
list of conditions and the following disclaimer. 2. Redistributions in binary
form must reproduce the above copyright notice, this list of conditions and the
following disclaimer in the documentation and/or other materials provided with
the distribution. THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND
CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR
CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY,
OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT,
STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY
OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH
DAMAGE.

Apache-2.0: see https://www.apache.org/licenses/LICENSE-2.0
MPL-2.0: see https://mozilla.org/MPL/2.0/
BSL-1.0: see https://www.boost.org/LICENSE_1_0.txt
Zlib: see https://opensource.org/license/zlib
"""


def cargo(*args):
    return subprocess.run(
        ["cargo", *args], cwd=ROOT, check=True, capture_output=True, encoding="utf-8"
    ).stdout


def linked_crates():
    """The `(name, version)` of every crate linked into a released program."""
    crates = set()
    for program in PROGRAMS:
        tree = cargo(
            "tree", "--locked", "-p", program, "--target", "all",
            "-e", "normal", "--prefix", "none", "-f", "{p}",
        )  # fmt: skip
        for line in tree.splitlines():
            words = line.split()
            if len(words) >= 2:
                crates.add((words[0], words[1].removeprefix("v")))
    return crates


def licence_texts(folder):
    files = {path for pattern in PATTERNS for path in folder.glob(pattern)}
    files.update(folder.glob("LICENSES/*"))
    for path in sorted(files):
        if path.is_file() and path.name not in SKIPPED:
            yield path.read_text(encoding="utf-8", errors="replace").strip()


def notices():
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1"))
    wanted = linked_crates()
    listing = []
    texts = {}
    bare = []
    for package in sorted(
        metadata["packages"], key=lambda p: (p["name"], p["version"])
    ):
        key = (package["name"], package["version"])
        if key not in wanted or package["name"].startswith("wolf-"):
            continue
        name = f"{package['name']} {package['version']}"
        listing.append(
            f"{name}: {package['license']} {package['repository'] or ''}".rstrip()
        )
        found = list(licence_texts(pathlib.Path(package["manifest_path"]).parent))
        if not found:
            authors = ", ".join(package["authors"]) or "its authors"
            bare.append(f"{name}: Copyright (c) {authors}")
        for text in found:
            texts.setdefault(text, []).append(name)

    parts = [
        "Third-party notices for EasyWolf",
        "The programs contain the work below, each under its own licence. The source of\n"
        "every library is available from https://crates.io at the version listed; EasyWolf\n"
        "uses the MPL-2.0 libraries unmodified. winit is the copy in third_party/winit of\n"
        "the EasyWolf repository.",
        "== Fonts and SoundFont ==\n\n" + ASSETS.strip(),
        "EasyWolf UI, the menu font, which also stands in for Segoe UI: Selawik Regular and\n"
        "Semibold, each with one glyph added and another name\n\n"
        + (MENU_FONT / "OFL.txt").read_text(encoding="utf-8").strip(),
        "== Libraries ==\n\n" + "\n".join(listing),
        "== Licence texts ==",
    ]
    for text, names in texts.items():
        parts.append(f"--- {', '.join(names)}\n\n{text}")
    parts.append(
        "== Libraries that ship no licence file ==\n\n"
        + "\n".join(bare)
        + "\n\n"
        + STANDARD_TEXTS.strip()
    )
    return "\n\n".join(parts) + "\n"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    pathlib.Path(sys.argv[1]).write_text(notices(), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
