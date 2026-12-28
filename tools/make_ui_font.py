#!/usr/bin/env python3
"""Makes a face of the menu font from Selawik release 1.01: the Regular (`selawk.ttf`)
or the Semibold (`selawksb.ttf`), which the headings are set in.

    python3 tools/make_ui_font.py selawk.ttf crates/wolf-ui/fonts/EasyWolfUI-Regular.ttf
    python3 tools/make_ui_font.py selawksb.ttf crates/wolf-ui/fonts/EasyWolfUI-Semibold.ttf

Needs fontTools. It adds U+25CF, the password dot Slint always embeds, and
renames the font: "Selawik" is a reserved name under its licence (OFL 1.1).
"""

import sys

from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

FAMILY = "EasyWolf UI"
DOT = 0x25CF
# The style of a face, by its weight.
STYLES = {400: "Regular", 600: "Semibold"}


def main():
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
