#!/usr/bin/env python3
"""Makes a face of the menu font from Selawik release 1.01: the Regular (`selawk.ttf`)
or the Semibold (`selawksb.ttf`), which the headings are set in.

    python3 tools/make_ui_font.py selawk.ttf crates/wolf-ui/fonts/EasyWolfUI-Regular.ttf
    python3 tools/make_ui_font.py selawksb.ttf crates/wolf-ui/fonts/EasyWolfUI-Semibold.ttf

Needs fontTools, and skia-pathops for the Japanese faces. It adds U+25CF, the password dot Slint always embeds, and
renames the font: "Selawik" is a reserved name under its licence (OFL 1.1).

The faces the menus are drawn with also hold Japanese, taken from Noto Sans JP
(`NotoSansJP[wght].ttf`, OFL 1.1) and put into the faces made above:

    python3 tools/make_ui_font.py --japanese NotoSansJP.ttf

which writes `EasyWolfUI-Japanese-Regular.ttf` and `-Semibold.ttf` beside them. They hold only
the characters the menus' text uses, so run it again when a translation brings in a new one: the
build of `wolf-ui` fails and names this command when they lack one. Noto's strokes are drawn as
contours that overlap; they are merged here, as a build draws an overlap as a blot.
"""

import io
import re
import sys
import tomllib
from pathlib import Path

from fontTools import subset
from fontTools.merge import Merger
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.ttLib.removeOverlaps import removeOverlaps
from fontTools.ttLib.scaleUpem import scale_upem
from fontTools.varLib.instancer import instantiateVariableFont

FAMILY = "EasyWolf UI"
DOT = 0x25CF
# The style of a face, by its weight.
STYLES = {400: "Regular", 600: "Semibold"}
ROOT = Path(__file__).resolve().parent.parent
FONTS = ROOT / "crates/wolf-ui/fonts"


def japanese_characters():
    """The characters the menus' text uses: the two tables' and the `.slint` files' own."""
    wanted = set()
    for table in (ROOT / "crates/wolf-text/lang").glob("*.toml"):
        sections = tomllib.loads(table.read_text(encoding="utf-8"))
        for name, entries in sections.items():
            # The web page draws its own text with the browser's fonts.
            if name != "web":
                wanted |= {ord(c) for value in entries.values() for c in value if c.isprintable()}
    for source in (ROOT / "crates/wolf-ui/ui").rglob("*.slint"):
        for line in source.read_text(encoding="utf-8").splitlines():
            if not line.lstrip().startswith("//"):
                for literal in re.findall(r'"((?:[^"\\]|\\.)*)"', line):
                    wanted |= {ord(c) for c in literal if c.isprintable() and ord(c) > 0x7F}
    return wanted


def japanese(noto):
    wanted = japanese_characters()
    for weight, style in STYLES.items():
        base = TTFont(FONTS / f"EasyWolfUI-{style}.ttf", recalcTimestamp=False)
        missing = wanted - set(base.getBestCmap())
        unknown = missing - set(TTFont(noto).getBestCmap())
        if unknown:
            sys.exit(f"{noto} lacks " + " ".join(f"U+{c:04X}" for c in sorted(unknown)))
        face = instantiateVariableFont(TTFont(noto), {"wght": weight})
        options = subset.Options()
        options.layout_features = []
        options.hinting = False
        options.drop_tables += ["vhea", "vmtx", "VORG", "BASE", "STAT", "GDEF", "GPOS", "GSUB"]
        subsetter = subset.Subsetter(options)
        subsetter.populate(unicodes=sorted(missing))
        subsetter.subset(face)
        scale_upem(face, base["head"].unitsPerEm)
        # After scaling, so that rounding cannot cross two contours again.
        removeOverlaps(face)
        # The two have to hold the same tables to be joined: the menus use neither the shaping
        # tables nor the hints.
        for tag in ("GDEF", "GPOS", "GSUB", "DSIG", "STAT", "FFTM", "fpgm", "prep", "cvt ", "gasp", "hdmx", "LTSH", "VDMX"):
            if tag in base:
                del base[tag]
        for glyph in base["glyf"].glyphs.values():
            glyph.expand(base["glyf"])
            glyph.removeHinting()
        parts = []
        for font in (base, face):
            part = io.BytesIO()
            font.save(part)
            part.seek(0)
            parts.append(part)
        merged = Merger().merge(parts)
        # The names, the weight and the line are the Latin face's.
        latin = TTFont(FONTS / f"EasyWolfUI-{style}.ttf")
        merged["name"] = latin["name"]
        merged["OS/2"].usWeightClass = weight
        for name in ("ascent", "descent", "lineGap"):
            setattr(merged["hhea"], name, getattr(latin["hhea"], name))
        for name in ("sTypoAscender", "sTypoDescender", "sTypoLineGap", "usWinAscent", "usWinDescent"):
            setattr(merged["OS/2"], name, getattr(latin["OS/2"], name))
        merged["head"].modified = latin["head"].modified
        merged.recalcTimestamp = False
        merged.save(FONTS / f"EasyWolfUI-Japanese-{style}.ttf")


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--japanese":
        japanese(sys.argv[2])
        return
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    font = TTFont(sys.argv[1], recalcTimestamp=False)
    em = font["head"].unitsPerEm
    # A circle of eight quadratic arcs, centred on the middle of a capital.
    centre_x, centre_y, radius = em * 0.30, em * 0.35, em * 0.22
    tan, cos = 0.41421356, 0.70710678
    ring = [
        (1, tan), (cos, cos), (tan, 1), (0, 1), (-tan, 1), (-cos, cos), (-1, tan), (-1, 0),
        (-1, -tan), (-cos, -cos), (-tan, -1), (0, -1), (tan, -1), (cos, -cos), (1, -tan), (1, 0),
    ]  # fmt: skip

    def point(pair):
        return (round(centre_x + radius * pair[0]), round(centre_y + radius * pair[1]))

    pen = TTGlyphPen(None)
    pen.moveTo(point((1, 0)))
    # Clockwise, as TrueType outer contours run.
    steps = list(reversed(ring[:-1])) + [ring[-1]]
    for index in range(0, len(steps), 2):
        pen.qCurveTo(point(steps[index]), point(steps[index + 1]))
    pen.closePath()

    name = "uni25CF"
    font.setGlyphOrder([*font.getGlyphOrder(), name])
    glyph = pen.glyph()
    font["glyf"][name] = glyph
    glyph.recalcBounds(font["glyf"])
    font["hmtx"][name] = (round(em * 0.60), glyph.xMin)
    for table in font["cmap"].tables:
        if table.isUnicode():
            table.cmap[DOT] = name

    # Read apart: a table that is loaded is written anew.
    style = STYLES[TTFont(sys.argv[1])["OS/2"].usWeightClass]
    names = {
        1: FAMILY,
        3: f"{FAMILY} {style}",
        4: FAMILY if style == "Regular" else f"{FAMILY} {style}",
        6: f"EasyWolfUI-{style}",
        16: FAMILY,
    }
    for record in list(font["name"].names):
        if record.nameID in names:
            record.string = names[record.nameID]
        elif record.nameID == 7:  # Microsoft's trademark notice for "Selawik".
            font["name"].names.remove(record)
    font.save(sys.argv[2])


if __name__ == "__main__":
    main()
