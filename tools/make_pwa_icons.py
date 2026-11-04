#!/usr/bin/env python3
"""
tools/make_pwa_icons.py

Writes the web client's app icons, crates/wolf-web/icon-192.png, icon-512.png and icon.svg, from
the one definition of the EASYWolf logo in tools/make_android_icon.py (the wolf head the Android
app and the Windows .ico use), with the standard library alone (no Pillow). The head sits inside
the central 66 % of the square, the safe zone of a maskable icon, so a launcher can crop it to a
circle or squircle without cutting into it.

Usage:
    python3 tools/make_pwa_icons.py [--out-dir crates/wolf-web]
"""

import argparse
from pathlib import Path

from icon_image import encode_png
from make_android_icon import ART, on_background, render, svg_icon

ROOT = Path(__file__).resolve().parent.parent

SIZES = (192, 512)


def icon_files():
    """The web client's icon files: {file name: bytes}."""
    files = {f"icon-{size}.png": encode_png(on_background(render(ART, size))) for size in SIZES}
    files["icon.svg"] = svg_icon().encode("utf-8")
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out-dir", type=Path, default=ROOT / "crates" / "wolf-web")
    args = parser.parse_args()
    for name, content in icon_files().items():
        path = args.out_dir / name
        path.write_bytes(content)
        print(f"wrote {path}")


if __name__ == "__main__":
    main()
