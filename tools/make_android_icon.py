# tools/make_android_icon.py
"""
Writes the Android launcher icon resources of crates/wolf-android/res/ from one definition.

    python3 tools/make_android_icon.py          rewrite the generic icon files in res/

THE GENERIC ICON IS A PLACEHOLDER. It is a flat, geometric wolf head drawn in code (a few
polygons, three colours on a solid background), good enough to tell the blank app from a
game's own. A designed icon is to replace it: drop PNGs of the same names into
crates/wolf-android/res/ (the names below) and they replace the generated ones. A rerun of
this script writes the placeholder over them again, so do not rerun it after that.

What the app's icon is made of (`res/`):

    mipmap-anydpi-v26/ic_launcher.xml        adaptive icon: background colour, foreground,
    mipmap-anydpi-v26/ic_launcher_round.xml  monochrome layer (the themed icon). The round
                                             variant is written for completeness; cargo-apk
                                             has no key to name it in the manifest.
    values/ic_launcher_background.xml        the background colour of the adaptive layers
    mipmap-<density>/ic_launcher_foreground.png    108/162/216/324/432 px, the art inside the
    mipmap-<density>/ic_launcher_monochrome.png    central 66% of the layer
    mipmap-<density>/ic_launcher.png         48/72/96/144/192 px legacy square icon

An APK packaged with a game gets the same files with the game's own icon (tools/package_apk.py
uses `game_files`): the image scaled by the largest whole factor that fits the central 66% of
the layer, nearest neighbour, centred.
"""

import math
import sys
from pathlib import Path

from icon_image import blank, centered_layer, encode_png, monochrome_of, over

ROOT = Path(__file__).resolve().parent.parent
RES_DIR = ROOT / "crates" / "wolf-android" / "res"

# Density -> pixels of the adaptive layers (108 dp) and of the legacy icon (48 dp).
DENSITIES = {
    "mdpi": (108, 48),
    "hdpi": (162, 72),
    "xhdpi": (216, 96),
    "xxhdpi": (324, 144),
    "xxxhdpi": (432, 192),
}

BACKGROUND = (0x26, 0x28, 0x2C, 255)
FUR = (0xDC, 0xE1, 0xE8, 255)
SHADE = (0x8A, 0x94, 0xA3, 255)
EYE = (0xFF, 0xB0, 0x2E, 255)

SUPERSAMPLE = 4

# --- the art, in a 108 x 108 layer; everything lies inside the central 66% (18..90) ---------


def _flip(points):
    """The mirror image of `points` about the vertical axis x = 54."""
    return [(108 - x, y) for x, y in points]


# The head, clockwise from the top centre: forehead, right ear, ruff, chin, left side.
HEAD = [
    (54, 34), (65, 35), (81, 21), (84, 48), (88, 63), (75, 70), (68, 82),
    (54, 88),
    (40, 82), (33, 70), (20, 63), (24, 48), (27, 21), (43, 35),
]
EAR_LEFT = [(30, 29), (41, 39), (28, 46)]
CHEEK_LEFT = [(24, 48), (35, 53), (33, 70), (20, 63)]
EYE_LEFT = [(35, 54), (47, 58), (42, 63)]
NOSE = [(48, 74), (60, 74), (54, 82)]

# (operation, colour, polygon): painted in order. "erase" clears the layer under the polygon.
ART = [
    ("fill", FUR, HEAD),
    ("fill", SHADE, EAR_LEFT),
    ("fill", SHADE, _flip(EAR_LEFT)),
    ("fill", SHADE, CHEEK_LEFT),
    ("fill", SHADE, _flip(CHEEK_LEFT)),
    ("fill", EYE, EYE_LEFT),
    ("fill", EYE, _flip(EYE_LEFT)),
    ("fill", BACKGROUND, NOSE),
]

# The themed-icon layer: the head's outline with the eyes and nose cut out.
MONOCHROME_ART = [
    ("fill", FUR, HEAD),
    ("erase", None, EYE_LEFT),
    ("erase", None, _flip(EYE_LEFT)),
    ("erase", None, NOSE),
]


# --- rasteriser ---------------------------------------------------------------------------


def coverage(points, size):
    """For each pixel of a `size` x `size` layer, how many of its SUPERSAMPLE x SUPERSAMPLE
    samples lie inside the polygon `points` (pixel coordinates); a sparse dict."""
    ss = SUPERSAMPLE
    counts = {}
    count = len(points)
    ys = [y for _, y in points]
    first = max(0, math.floor(min(ys)))
    last = min(size - 1, math.floor(max(ys)))
    for py in range(first, last + 1):
        for sy in range(ss):
            y = py + (sy + 0.5) / ss
            crossings = []
            for i in range(count):
                ax, ay = points[i]
                bx, by = points[(i + 1) % count]
                if ay <= y < by or by <= y < ay:
                    crossings.append(ax + (y - ay) * (bx - ax) / (by - ay))
            crossings.sort()
            for k in range(0, len(crossings) - 1, 2):
                a = max(0, math.ceil(crossings[k] * ss - 0.5))
                b = min(size * ss, math.ceil(crossings[k + 1] * ss - 0.5))
                if b <= a:
                    continue
                for px in range(a // ss, (b - 1) // ss + 1):
                    inside = min(b, (px + 1) * ss) - max(a, px * ss)
                    counts[(px, py)] = counts.get((px, py), 0) + inside
    return counts


def render(art, size):
    """The `art` (108-unit layer coordinates) as a `size` x `size` RGBA layer, anti-aliased."""
    layer = blank(size, size)
    scale = size / 108
    total = SUPERSAMPLE * SUPERSAMPLE
    for operation, color, polygon in art:
        cover = coverage([(x * scale, y * scale) for x, y in polygon], size)
        if operation == "fill":
            patch = blank(size, size)
            for (px, py), n in cover.items():
                at = (py * size + px) * 4
                patch.rgba[at:at + 3] = bytes(color[:3])
                patch.rgba[at + 3] = (255 * n + total // 2) // total
            over(layer, patch)
        else:
            for (px, py), n in cover.items():
                at = (py * size + px) * 4 + 3
                layer.rgba[at] = layer.rgba[at] * (total - n) // total
    return layer


def on_background(layer):
    """`layer` composited over the opaque background colour."""
    base = blank(layer.width, layer.height, BACKGROUND)
    over(base, layer)
    return base


# --- the files ---------------------------------------------------------------------------

ADAPTIVE_XML = """<?xml version="1.0" encoding="utf-8"?>
<!-- Written by tools/make_android_icon.py. The layers are PNGs in the mipmap-* folders;
     replace them with a designed icon of the same names. -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background"/>
    <foreground android:drawable="@mipmap/ic_launcher_foreground"/>
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome"/>
</adaptive-icon>
"""

BACKGROUND_XML = """<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">#{:02X}{:02X}{:02X}</color>
</resources>
""".format(*BACKGROUND[:3])


def static_files():
    """The files that do not depend on the art: {path relative to res/: bytes}."""
    return {
        "mipmap-anydpi-v26/ic_launcher.xml": ADAPTIVE_XML.encode(),
        "mipmap-anydpi-v26/ic_launcher_round.xml": ADAPTIVE_XML.encode(),
        "values/ic_launcher_background.xml": BACKGROUND_XML.encode(),
    }


def generic_files():
    """Every file of the generic icon: {path relative to res/: bytes}."""
    files = static_files()
    for density, (layer_size, legacy_size) in DENSITIES.items():
        files[f"mipmap-{density}/ic_launcher_foreground.png"] = encode_png(
            render(ART, layer_size)
        )
        files[f"mipmap-{density}/ic_launcher_monochrome.png"] = encode_png(
            render(MONOCHROME_ART, layer_size)
        )
        files[f"mipmap-{density}/ic_launcher.png"] = encode_png(
            on_background(render(ART, legacy_size))
        )
    return files


# The sizes of the generic icon in a Windows .ico file (all PNG-compressed entries).
ICO_SIZES = (16, 32, 48, 64, 128, 256)


def generic_ico():
    """The generic EASYWolf icon as the bytes of a Windows .ico file: the wolf head on its
    background colour, at `ICO_SIZES`."""
    from pe_icon import build_ico

    return build_ico(
        [
            (size, size, 32, encode_png(on_background(render(ART, size))))
            for size in ICO_SIZES
        ]
    )


def game_files(image):
    """The PNG files of an icon made from `image` (an `Image`, a game's own icon):
    {path relative to res/: bytes}. The image is scaled crisp and centred as the module
    docstring says; the XML files and the background colour are the generic ones."""
    files = {}
    for density, (layer_size, legacy_size) in DENSITIES.items():
        foreground = centered_layer(image, layer_size)
        files[f"mipmap-{density}/ic_launcher_foreground.png"] = encode_png(foreground)
        files[f"mipmap-{density}/ic_launcher_monochrome.png"] = encode_png(
            monochrome_of(foreground)
        )
        files[f"mipmap-{density}/ic_launcher.png"] = encode_png(
            on_background(centered_layer(image, legacy_size))
        )
    return files


def main():
    files = generic_files()
    for relative, content in files.items():
        target = RES_DIR / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)
    total = sum(len(content) for content in files.values())
    print(f"wrote {len(files)} files ({total / 1024:.0f} KiB) to {RES_DIR}")


if __name__ == "__main__":
    sys.exit(main())
