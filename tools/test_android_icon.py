#!/usr/bin/env python3
# Tests of the launcher icon tools (tools/icon_image.py, tools/make_android_icon.py): PNG
# round trips, crisp scaling (no new colours, the largest whole factor, centred), the layers
# made from a game's icon, the rasteriser, and the generic icon reproduced pixel for pixel from
# the committed crates/wolf-android/res/.
#
#   python3 -m unittest tools/test_android_icon.py        (or `just test-tools`)
import pathlib
import struct
import sys
import unittest
import zlib

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import icon_image  # noqa: E402
import make_android_icon as make  # noqa: E402

FOUR = [(200, 30, 30, 255), (30, 200, 30, 255), (30, 30, 200, 255), (240, 240, 20, 255)]
CLEAR = (0, 0, 0, 0)


def art(width, height, hole=True):
    """An image of the four colours in blocks, with a transparent corner unless `hole` is off."""
    image = icon_image.Image(width, height)
    for y in range(height):
        for x in range(width):
            color = CLEAR if hole and (x, y) == (0, 0) else FOUR[(x * 2 // width) + 2 * (y * 2 // height)]
            at = (y * width + x) * 4
            image.rgba[at:at + 4] = bytes(color)
    return image


def same_file(test, name, found, expected):
    """A committed file equals the script's output. PNG bytes depend on the zlib build that
    compressed them (zlib-ng and classic zlib give different streams for the same pixels), so
    PNGs are compared by decoded size and pixels and everything else byte for byte."""
    if name.endswith(".png"):
        a, b = icon_image.decode_png(found), icon_image.decode_png(expected)
        test.assertEqual((a.width, a.height), (b.width, b.height), f"{name} size differs")
        test.assertEqual(bytes(a.rgba), bytes(b.rgba), f"{name} pixels differ from the script's output")
    else:
        test.assertEqual(found, expected, f"{name} differs from the script's output")


def bounding_box(image):
    cells = [
        (x, y)
        for y in range(image.height)
        for x in range(image.width)
        if image.pixel(x, y)[3] != 0
    ]
    xs, ys = [c[0] for c in cells], [c[1] for c in cells]
    return min(xs), min(ys), max(xs) + 1, max(ys) + 1


def png(width, height, depth, color, rows, extra=()):
    """A PNG built by hand with filter 0 rows; `rows` are raw scanline bytes."""
    def chunk(kind, payload):
        body = kind + payload
        return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(b"\0" + row for row in rows)
    return (
        icon_image.PNG_SIGNATURE
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, depth, color, 0, 0, 0))
        + b"".join(chunk(kind, payload) for kind, payload in extra)
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


class PngTest(unittest.TestCase):
    def test_a_round_trip_keeps_every_pixel(self):
        image = art(13, 7)
        again = icon_image.decode_png(icon_image.encode_png(image))
        self.assertEqual((again.width, again.height), (13, 7))
        self.assertEqual(bytes(again.rgba), bytes(image.rgba))

    def test_the_same_image_gives_the_same_bytes(self):
        self.assertEqual(icon_image.encode_png(art(9, 9)), icon_image.encode_png(art(9, 9)))

    def test_other_colour_types_are_read(self):
        # 4-bit palette with a transparency entry: indexes 0 1 2 | 2 1 0 (second row padded).
        palette = (b"PLTE", bytes([255, 0, 0, 0, 255, 0, 0, 0, 255]))
        alpha = (b"tRNS", bytes([255, 128]))
        image = icon_image.decode_png(png(3, 2, 4, 3, [b"\x01\x20", b"\x21\x00"], [palette, alpha]))
        self.assertEqual(image.pixel(0, 0), (255, 0, 0, 255))
        self.assertEqual(image.pixel(1, 0), (0, 255, 0, 128))
        self.assertEqual(image.pixel(2, 0), (0, 0, 255, 255))
        self.assertEqual(image.pixel(0, 1), (0, 0, 255, 255))
        # 8-bit grey with alpha.
        grey = icon_image.decode_png(png(2, 1, 8, 4, [bytes([100, 255, 50, 0])]))
        self.assertEqual([grey.pixel(0, 0), grey.pixel(1, 0)], [(100, 100, 100, 255), (50, 50, 50, 0)])
        # 16-bit RGB.
        wide = icon_image.decode_png(png(1, 1, 16, 2, [bytes([255, 255, 0, 0, 128, 0])]))
        self.assertEqual(wide.pixel(0, 0), (255, 0, 127, 255))

    def test_filters_are_undone(self):
        # Sub, Up, Average and Paeth rows of a 2x4 RGBA image, built from the unfiltered rows.
        rows = [bytes([10, 20, 30, 255, 40, 50, 60, 255]), bytes([15, 25, 35, 255, 45, 55, 65, 200]),
                bytes([1, 2, 3, 255, 4, 5, 6, 255]), bytes([100, 90, 80, 255, 70, 60, 50, 255])]

        def sub(row):
            return bytes((v - (row[i - 4] if i >= 4 else 0)) & 255 for i, v in enumerate(row))

        def up(row, above):
            return bytes((v - a) & 255 for v, a in zip(row, above))

        def average(row, above):
            return bytes(
                (v - (((row[i - 4] if i >= 4 else 0) + above[i]) >> 1)) & 255
                for i, v in enumerate(row)
            )

        def paeth(row, above):
            out = bytearray()
            for i, v in enumerate(row):
                a = row[i - 4] if i >= 4 else 0
                c = above[i - 4] if i >= 4 else 0
                out.append((v - icon_image._paeth(a, above[i], c)) & 255)
            return bytes(out)

        raw = (b"\1" + sub(rows[0]) + b"\2" + up(rows[1], rows[0])
               + b"\3" + average(rows[2], rows[1]) + b"\4" + paeth(rows[3], rows[2]))
        header = struct.pack(">IIBBBBB", 2, 4, 8, 6, 0, 0, 0)

        def chunk(kind, payload):
            body = kind + payload
            return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body))

        data = (icon_image.PNG_SIGNATURE + chunk(b"IHDR", header)
                + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
        self.assertEqual(bytes(icon_image.decode_png(data).rgba), b"".join(rows))

    def test_what_is_not_a_readable_png_raises(self):
        good = icon_image.encode_png(art(4, 4))
        for name, data in {
            "empty": b"",
            "text": b"GIF89a....",
            "truncated": good[:40],
            "no pixels": good[:33],
            "interlaced": png(1, 1, 8, 6, [bytes(4)]).replace(b"\x08\x06\x00\x00\x00", b"\x08\x06\x00\x00\x01", 1),
        }.items():
            with self.assertRaises(icon_image.ImageError, msg=name):
                icon_image.decode_png(data)


class CrispScalingTest(unittest.TestCase):
    SIZES = [(16, 16), (24, 24), (32, 32), (48, 48), (128, 128), (256, 256), (32, 16)]

    def test_a_layer_has_no_colour_the_image_lacks_and_the_whole_factor_fits(self):
        for width, height in self.SIZES:
            image = art(width, height, hole=False)
            longest = max(width, height)
            for layer_size in (108, 162, 216, 324, 432):
                layer = icon_image.centered_layer(image, layer_size)
                self.assertEqual((layer.width, layer.height), (layer_size, layer_size))
                self.assertLessEqual(layer.colors(), image.colors() | {bytes(CLEAR)})
                box = layer_size * 66 // 100
                factor = box // longest
                if factor >= 1:
                    expected = (width * factor, height * factor)  # the largest whole factor
                else:
                    expected = (max(1, width * box // longest), max(1, height * box // longest))
                left, top, right, bottom = bounding_box(layer)
                self.assertEqual((right - left, bottom - top), expected, (width, layer_size))

    def test_the_image_is_centred(self):
        image = icon_image.Image(4, 4, bytes(FOUR[0]) * 16)
        layer = icon_image.centered_layer(image, 108)  # box 71, factor 17, 68 px
        left, top, right, bottom = bounding_box(layer)
        self.assertEqual((right - left, bottom - top), (68, 68))
        self.assertEqual((left, top), (20, 20))
        self.assertEqual(108 - right, left)

    def test_a_large_image_is_cut_down_by_nearest_neighbour(self):
        image = art(256, 256)
        fitted = icon_image.fit_crisp(image, 71)
        self.assertEqual((fitted.width, fitted.height), (71, 71))
        self.assertLessEqual(fitted.colors(), image.colors())

    def test_scaling_up_repeats_pixels_exactly(self):
        image = art(5, 3)
        big = icon_image.scale_nearest(image, 15, 9)
        for y in range(9):
            for x in range(15):
                self.assertEqual(big.pixel(x, y), image.pixel(x // 3, y // 3))

    def test_the_monochrome_layer_is_black_with_the_alpha_of_the_foreground(self):
        layer = icon_image.centered_layer(art(32, 32), 216)
        mono = icon_image.monochrome_of(layer)
        for at in range(0, len(layer.rgba), 4):
            self.assertEqual(tuple(mono.rgba[at:at + 4]), (0, 0, 0, layer.rgba[at + 3]))

    def test_a_games_icon_is_transparent_and_has_no_adaptive_layers(self):
        image = art(32, 32)
        files = make.game_files(image)
        # Every adaptive-icon file is present and `None`: the build removes it.
        adaptive = set(make.static_files()) | {
            f"mipmap-{density}/ic_launcher_{layer}.png"
            for density in make.DENSITIES
            for layer in ("foreground", "monochrome")
        }
        self.assertEqual({path for path, content in files.items() if content is None}, adaptive)
        self.assertEqual(len(files), 3 + 3 * len(make.DENSITIES))
        for density, (_layer_size, legacy_size) in make.DENSITIES.items():
            legacy = icon_image.decode_png(files[f"mipmap-{density}/ic_launcher.png"])
            self.assertEqual((legacy.width, legacy.height), (legacy_size, legacy_size))
            self.assertFalse(legacy.is_opaque())
            # The canvas corner is clear (the margin of a whole-factor fit, or `art`'s hole), and
            # the middle holds the art.
            self.assertEqual(legacy.pixel(0, 0), CLEAR)
            self.assertEqual(legacy.pixel(legacy_size // 2, legacy_size // 2)[3], 255)
            # Only the game's own colours: no background square behind them.
            self.assertLessEqual(legacy.colors(), image.colors())
            self.assertNotIn(bytes(make.BACKGROUND), legacy.colors())
            # The image fills the box (share=100), not the central 66%.
            expected = icon_image.centered_layer(image, legacy_size, share=100)
            self.assertEqual(legacy.rgba, expected.rgba)


class SvgIconTest(unittest.TestCase):
    def test_the_svg_draws_the_art_on_the_rounded_background(self):
        import xml.etree.ElementTree as ET

        svg = make.svg_icon()
        root = ET.fromstring(svg)
        ns = "{http://www.w3.org/2000/svg}"
        self.assertEqual(root.tag, ns + "svg")
        self.assertEqual(root.get("viewBox"), "0 0 108 108")
        rect, *polygons = list(root)
        self.assertEqual(rect.tag, ns + "rect")
        self.assertEqual((rect.get("width"), rect.get("height"), rect.get("rx")), ("108", "108", "24"))
        self.assertEqual(rect.get("fill"), "#101216")
        self.assertEqual(len(polygons), len(make.ART))
        for element, (operation, color, polygon) in zip(polygons, make.ART):
            self.assertEqual(operation, "fill")
            self.assertEqual(element.tag, ns + "polygon")
            self.assertEqual(element.get("fill"), "#{:02X}{:02X}{:02X}".format(*color[:3]))
            points = [tuple(map(float, pair.split(","))) for pair in element.get("points").split()]
            self.assertEqual(points, [(float(x), float(y)) for x, y in polygon])
        self.assertEqual(svg, make.svg_icon())

    def test_the_web_icons_are_what_the_script_writes(self):
        import make_pwa_icons

        expected = make_pwa_icons.icon_files()
        self.assertEqual(sorted(expected), ["icon-192.png", "icon-512.png", "icon.svg"])
        for name, content in expected.items():
            found = (make_pwa_icons.ROOT / "crates" / "wolf-web" / name).read_bytes()
            if name.endswith(".svg"):
                # git may check text files out with the platform's line ending.
                found = found.replace(b"\r\n", b"\n")
            same_file(self, name, found, content)
        art_png = icon_image.decode_png(expected["icon-192.png"])
        self.assertTrue(art_png.is_opaque())
        self.assertEqual(art_png.pixel(0, 0), make.BACKGROUND)


class RasteriserTest(unittest.TestCase):
    def test_a_square_on_pixel_edges_covers_whole_pixels(self):
        cover = make.coverage([(2, 2), (4, 2), (4, 4), (2, 4)], 8)
        full = make.SUPERSAMPLE ** 2
        self.assertEqual(cover, {(x, y): full for x in (2, 3) for y in (2, 3)})

    def test_a_diagonal_edge_is_anti_aliased(self):
        cover = make.coverage([(0, 0), (4, 0), (0, 4)], 4)
        full = make.SUPERSAMPLE ** 2
        self.assertEqual(cover[(0, 0)], full)
        self.assertEqual(cover[(1, 1)], full)
        # The edge crosses pixel (2, 1) corner to corner: of its 4 x 4 samples, the ones whose
        # centre lies inside are 1 + 2 + 3 of the rows.
        self.assertEqual(cover[(2, 1)], 6)
        self.assertNotIn((3, 3), cover)

    def test_the_art_lies_inside_the_central_66_percent_of_the_layer(self):
        layer = make.render(make.ART, 108)
        left, top, right, bottom = bounding_box(layer)
        self.assertGreaterEqual((left, top), (18, 18))
        self.assertLessEqual((right, bottom), (90, 90))


class GenericIconTest(unittest.TestCase):
    def test_the_committed_files_are_what_the_script_writes(self):
        expected = make.generic_files()
        on_disk = {
            path.relative_to(make.RES_DIR).as_posix(): path.read_bytes()
            for path in make.RES_DIR.rglob("*")
            if path.is_file()
        }
        # `values/strings.xml` is the app's name, not part of the icon.
        self.assertIn("values/strings.xml", on_disk)
        del on_disk["values/strings.xml"]
        self.assertEqual(sorted(on_disk), sorted(expected))
        for name, content in expected.items():
            found = on_disk[name]
            if name.endswith(".xml"):
                # git may check text files out with the platform's line ending.
                found = found.replace(b"\r\n", b"\n")
            same_file(self, name, found, content)

    def test_the_adaptive_icon_names_its_layers(self):
        xml = make.static_files()["mipmap-anydpi-v26/ic_launcher.xml"].decode()
        for layer in ("background", "foreground", "monochrome"):
            self.assertIn(f"<{layer} ", xml)
        self.assertIn("@mipmap/ic_launcher_foreground", xml)
        self.assertIn("@mipmap/ic_launcher_monochrome", xml)


if __name__ == "__main__":
    unittest.main()
