#!/usr/bin/env python3
"""
tools/make_pwa_icons.py

Draws the web client's app icons, crates/wolf-web/icon-192.png and
icon-512.png, with the standard library alone (no Pillow): a wolf head on the
manifest's dark theme colour. The artwork stays inside the central 80 % of the
square, the safe zone of a maskable icon, so a launcher can crop it to a
circle or squircle without cutting into it.

Usage:
    python3 tools/make_pwa_icons.py [--out-dir crates/wolf-web]
"""

import argparse
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

BACKGROUND = (0x12, 0x12, 0x12)
HEAD = (0xE8, 0xE8, 0xEE)
SHADE = (0x9A, 0x9E, 0xB4)
EYE = (0x12, 0x12, 0x12)
SIZES = (192, 512)
SAMPLES = 3  # per axis, for anti-aliasing

# The artwork on a unit square (y grows downwards): the head outline, the
# inner ears, the muzzle and the eyes.
HEAD_POLY = [
    (0.50, 0.80), (0.33, 0.66), (0.24, 0.48), (0.23, 0.22), (0.38, 0.35),
    (0.62, 0.35), (0.77, 0.22), (0.76, 0.48), (0.67, 0.66),
]
MUZZLE_POLY = [(0.50, 0.80), (0.40, 0.62), (0.60, 0.62)]
EAR_POLYS = [
    [(0.285, 0.31), (0.33, 0.40), (0.285, 0.46)],
    [(0.715, 0.31), (0.67, 0.40), (0.715, 0.46)],
]
EYE_POLYS = [
    [(0.375, 0.485), (0.445, 0.505), (0.385, 0.535)],
    [(0.625, 0.485), (0.555, 0.505), (0.615, 0.535)],
]
LAYERS = [(HEAD_POLY, HEAD), (MUZZLE_POLY, SHADE)] + [(p, SHADE) for p in EAR_POLYS] + [
    (p, EYE) for p in EYE_POLYS
]


def inside(poly, x, y):
    """Even-odd point-in-polygon test."""
    hit = False
    j = len(poly) - 1
    for i, (xi, yi) in enumerate(poly):
        xj, yj = poly[j]
        if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
            hit = not hit
        j = i
    return hit


def render(size):
    """The icon as rows of RGB bytes."""
    rows = []
    for py in range(size):
        row = bytearray()
        for px in range(size):
            total = [0, 0, 0]
            for sy in range(SAMPLES):
                for sx in range(SAMPLES):
                    x = (px + (sx + 0.5) / SAMPLES) / size
                    y = (py + (sy + 0.5) / SAMPLES) / size
                    colour = BACKGROUND
                    for poly, layer in LAYERS:
                        if inside(poly, x, y):
                            colour = layer
                    for k in range(3):
                        total[k] += colour[k]
            row.extend(c // (SAMPLES * SAMPLES) for c in total)
        rows.append(bytes(row))
    return rows


def png(size, rows):
    """An 8-bit RGB PNG of `rows`."""

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(b"\x00" + row for row in rows)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out-dir", type=Path, default=ROOT / "crates" / "wolf-web")
    args = parser.parse_args()
    for size in SIZES:
        path = args.out_dir / f"icon-{size}.png"
        path.write_bytes(png(size, render(size)))
        print(f"wrote {path}")


if __name__ == "__main__":
    main()
