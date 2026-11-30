#!/usr/bin/env python3
# tools/test_pe_icon.py
# Tests of the icon reader (tools/pe_icon.py) on executables built here: 32-bit and 24-bit
# DIBs, paletted DIBs with the AND mask, PNG-compressed entries, an executable without an icon,
# one with the stock icon, and garbage. Made-up images only.
#
#   python3 -m unittest tools/test_pe_icon.py        (or `just test-tools`)
import hashlib
import pathlib
import struct
import sys
import tempfile
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import icon_image  # noqa: E402
import pe_icon  # noqa: E402

RED = (255, 0, 0, 255)
GREEN = (0, 255, 0, 255)
BLUE = (0, 0, 255, 255)
CLEAR = (0, 0, 0, 0)


def pixels_of(rows):
    """An `Image` from rows (top first) of (R, G, B, A) tuples."""
    return icon_image.Image(
        len(rows[0]), len(rows), bytes(v for row in rows for pixel in row for v in pixel)
    )


def padded(row, multiple=4):
    return row + bytes(-len(row) % multiple)


def dib_header(width, height, bits, colors_used=0):
    return struct.pack("<IiiHHIIiiII", 40, width, height * 2, 1, bits, 0, 0, 0, 0, colors_used, 0)


def and_mask(rows, transparent):
    """The 1-bit mask, bottom row first: 1 where the pixel (x, y) is transparent."""
    out = bytearray()
    for y in reversed(range(len(rows))):
        bits = 0
        row = bytearray()
        for x in range(len(rows[0])):
            bits = (bits << 1) | (1 if transparent(x, y) else 0)
            if x % 8 == 7:
                row.append(bits)
                bits = 0
        if len(rows[0]) % 8:
            row.append(bits << (8 - len(rows[0]) % 8))
        out += padded(bytes(row))
    return bytes(out)


def dib32(rows, mask_transparent=None):
    """A 32-bit DIB; with `mask_transparent`, the alpha channel is all zero and the mask decides."""
    height, width = len(rows), len(rows[0])
    body = bytearray()
    for row in reversed(rows):
        for r, g, b, a in row:
            body += bytes((b, g, r, 0 if mask_transparent else a))
    mask = and_mask(rows, mask_transparent or (lambda x, y: False))
    return dib_header(width, height, 32) + bytes(body) + mask


def dib24(rows, transparent):
    height, width = len(rows), len(rows[0])
    body = bytearray()
    for row in reversed(rows):
        body += padded(bytes(v for r, g, b, _ in row for v in (b, g, r)))
    return dib_header(width, height, 24) + bytes(body) + and_mask(rows, transparent)


def dib_paletted(index_rows, palette, bits, transparent):
    """An 8-bit or 4-bit DIB: `index_rows` (top first) of palette indices, `palette` as (R, G, B)."""
    height, width = len(index_rows), len(index_rows[0])
    table = b"".join(bytes((b, g, r, 0)) for r, g, b in palette)
    body = bytearray()
    for row in reversed(index_rows):
        if bits == 8:
            body += padded(bytes(row))
        else:
            packed = bytearray()
            for i in range(0, len(row), 2):
                packed.append((row[i] << 4) | (row[i + 1] if i + 1 < len(row) else 0))
            body += padded(bytes(packed))
    header = dib_header(width, height, bits, len(palette))
    return header + table + bytes(body) + and_mask(index_rows, transparent)


def group(entries):
    """An icon group: `entries` are (width, height, bits, icon id, blob size)."""
    out = struct.pack("<HHH", 0, 1, len(entries))
    for width, height, bits, icon_id, size in entries:
        out += struct.pack("<BBBBHHIH", width % 256, height % 256, 0, 0, 1, bits, size, icon_id)
    return out


def pe_with_resources(resources, section_rva=0x1000):
    """A PE32 file whose only section holds `resources`: {type: [(id, blob), ...]}."""
    # Layout of the resource section: root directory, a directory per type, a directory and a
    # data entry per resource, then the blobs.
    types = list(resources.items())
    cursor = 16 + 8 * len(types)
    type_at = {}
    for kind, items in types:
        type_at[kind] = cursor
        cursor += 16 + 8 * len(items)
    name_at, entry_at = {}, {}
    for kind, items in types:
        for icon_id, _ in items:
            name_at[kind, icon_id] = cursor
            cursor += 24
    for kind, items in types:
        for icon_id, _ in items:
            entry_at[kind, icon_id] = cursor
            cursor += 16
    blob_at = {}
    for kind, items in types:
        for icon_id, blob in items:
            blob_at[kind, icon_id] = cursor
            cursor += (len(blob) + 3) // 4 * 4
    section = bytearray(cursor)

    def directory(at, entries):
        struct.pack_into("<IIHHHH", section, at, 0, 0, 0, 0, 0, len(entries))
        for i, (key, target) in enumerate(entries):
            struct.pack_into("<II", section, at + 16 + 8 * i, key, target)

    directory(0, [(kind, 0x80000000 | type_at[kind]) for kind, _ in types])
    for kind, items in types:
        directory(type_at[kind], [(i, 0x80000000 | name_at[kind, i]) for i, _ in items])
        for icon_id, blob in items:
            directory(name_at[kind, icon_id], [(0x409, entry_at[kind, icon_id])])
            struct.pack_into(
                "<IIII", section, entry_at[kind, icon_id],
                section_rva + blob_at[kind, icon_id], len(blob), 0, 0,
            )
            section[blob_at[kind, icon_id]:blob_at[kind, icon_id] + len(blob)] = blob

    return pe_file(bytes(section), section_rva)


def pe_file(section, rva=0x1000, with_directory=True):
    dos = bytearray(64)
    dos[:2] = b"MZ"
    struct.pack_into("<I", dos, 0x3C, 64)
    coff = b"PE\0\0" + struct.pack("<HHIIIHH", 0x14C, 1, 0, 0, 0, 224, 0x102)
    optional = bytearray(224)
    struct.pack_into("<H", optional, 0, 0x10B)
    if with_directory:
        struct.pack_into("<II", optional, 96 + 8 * 2, rva, len(section))
    table = struct.pack(
        "<8sIIIIIIHHI", b".rsrc", len(section), rva, len(section), 0x200, 0, 0, 0, 0, 0x40000040
    )
    header = bytes(dos) + coff + bytes(optional) + table
    return header + bytes(0x200 - len(header)) + section


def exe_with_icon(entries):
    """An executable carrying one icon group of `entries`: (width, height, bits, blob)."""
    icons = [(i + 1, blob) for i, (_, _, _, blob) in enumerate(entries)]
    listed = [(w, h, bits, i + 1, len(blob)) for i, (w, h, bits, blob) in enumerate(entries)]
    return pe_with_resources({pe_icon.RT_ICON: icons, pe_icon.RT_GROUP_ICON: [(1, group(listed))]})


class ReaderTest(unittest.TestCase):
    def test_a_32_bit_dib_keeps_its_alpha_and_reads_bottom_up(self):
        rows = [[RED, GREEN], [BLUE, (9, 9, 9, 128)]]
        found = pe_icon.read_icon(exe_with_icon([(2, 2, 32, dib32(rows))]))
        self.assertEqual(found.kind, pe_icon.CUSTOM)
        self.assertEqual(bytes(found.image.rgba), bytes(pixels_of(rows).rgba))

    def test_a_32_bit_dib_without_alpha_follows_the_mask(self):
        rows = [[RED, GREEN], [BLUE, RED]]
        blob = dib32(rows, mask_transparent=lambda x, y: (x, y) == (1, 0))
        image = pe_icon.read_icon(exe_with_icon([(2, 2, 32, blob)])).image
        self.assertEqual(image.pixel(1, 0), (0, 255, 0, 0))
        self.assertEqual(image.pixel(0, 0), RED)
        self.assertEqual(image.pixel(0, 1), BLUE)

    def test_a_24_bit_dib_follows_the_mask(self):
        rows = [[RED, GREEN, BLUE]] * 3
        blob = dib24(rows, lambda x, y: x == 2)
        image = pe_icon.read_icon(exe_with_icon([(3, 3, 24, blob)])).image
        self.assertEqual([image.pixel(x, 1) for x in range(3)], [RED, GREEN, (0, 0, 255, 0)])

    def test_a_paletted_dib_follows_the_palette_and_the_mask(self):
        palette = [(255, 0, 0), (0, 255, 0), (0, 0, 255)]
        indexes = [[0, 1, 2, 1, 0, 2, 1, 0, 2], [2, 2, 1, 0, 0, 1, 2, 2, 1]]
        for bits in (8, 4):
            blob = dib_paletted(indexes, palette, bits, lambda x, y: (x, y) == (8, 1))
            found = pe_icon.read_icon(exe_with_icon([(9, 2, bits, blob)]))
            self.assertEqual(found.kind, pe_icon.CUSTOM, bits)
            image = found.image
            for y, row in enumerate(indexes):
                for x, index in enumerate(row):
                    alpha = 0 if (x, y) == (8, 1) else 255
                    self.assertEqual(image.pixel(x, y), (*palette[index], alpha), (bits, x, y))

    def test_a_png_compressed_entry_is_decoded(self):
        art = pixels_of([[RED, CLEAR, BLUE], [GREEN, (10, 20, 30, 77), RED]])
        found = pe_icon.read_icon(exe_with_icon([(0, 0, 32, icon_image.encode_png(art))]))
        self.assertEqual(found.kind, pe_icon.CUSTOM)
        self.assertEqual(bytes(found.image.rgba), bytes(art.rgba))
        self.assertIn("PNG", found.detail)

    def test_the_largest_image_of_the_group_is_the_one_read(self):
        exe = exe_with_icon([
            (2, 2, 32, dib32([[RED] * 2] * 2)),
            (4, 4, 32, dib32([[BLUE] * 4] * 4)),
            (1, 1, 32, dib32([[GREEN]])),
        ])
        image = pe_icon.read_icon(exe).image
        self.assertEqual((image.width, image.height), (4, 4))
        self.assertEqual(image.pixel(0, 0), BLUE)

    def test_an_image_that_does_not_decode_leaves_the_next_largest(self):
        exe = exe_with_icon([(2, 2, 32, dib32([[GREEN] * 2] * 2)), (4, 4, 32, b"not an image")])
        image = pe_icon.read_icon(exe).image
        self.assertEqual((image.width, image.pixel(0, 0)), (2, GREEN))

    def test_an_executable_without_an_icon_has_none(self):
        exe = pe_with_resources({10: [(1, b"some other resource")]})
        self.assertEqual(pe_icon.read_icon(exe).kind, pe_icon.NONE)
        plain = pe_file(bytes(16), with_directory=False)
        self.assertEqual(pe_icon.read_icon(plain).kind, pe_icon.NONE)

    def test_the_stock_icon_is_told_by_its_digest(self):
        blob = dib32([[RED] * 2] * 2)
        exe = exe_with_icon([(2, 2, 32, blob)])
        self.assertEqual(pe_icon.read_icon(exe).kind, pe_icon.CUSTOM)
        with mock.patch.object(pe_icon, "STOCK_DIGEST", hashlib.sha256(blob).hexdigest()):
            found = pe_icon.read_icon(exe)
        self.assertEqual(found.kind, pe_icon.STOCK)
        self.assertIsNone(found.image)

    def test_the_stock_digest_is_a_sha256(self):
        self.assertRegex(pe_icon.STOCK_DIGEST, r"^[0-9a-f]{64}$")

    def test_garbage_is_unreadable_and_never_raises(self):
        good = exe_with_icon([(2, 2, 32, dib32([[RED] * 2] * 2))])
        for name, data in {
            "empty": b"",
            "text": b"this is not an executable at all" * 20,
            "dos header only": b"MZ" + bytes(62),
            "truncated": good[:0x230],
            "bad signature": good[:64] + b"XXXX" + good[68:],
            "pointer past the end": good[:60] + struct.pack("<I", 1 << 30) + good[64:],
        }.items():
            self.assertEqual(pe_icon.read_icon(data).kind, pe_icon.UNREADABLE, name)
        for noise in range(0, 200, 7):
            damaged = bytearray(good)
            damaged[0x200 + noise] ^= 0xFF
            self.assertIn(
                pe_icon.read_icon(bytes(damaged)).kind,
                (pe_icon.CUSTOM, pe_icon.UNREADABLE, pe_icon.NONE),
            )

    def test_a_file_on_disk(self):
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "Game.exe"
            path.write_bytes(exe_with_icon([(2, 2, 32, dib32([[RED] * 2] * 2))]))
            self.assertEqual(pe_icon.load_icon(path).kind, pe_icon.CUSTOM)
            self.assertEqual(pe_icon.load_icon(pathlib.Path(folder) / "missing.exe").kind, pe_icon.UNREADABLE)
        self.assertEqual(pe_icon.load_icon(None).kind, pe_icon.NONE)


def version_info(major, minor, signature=0xFEEF04BD):
    """A VS_VERSIONINFO block of file version `major.minor`."""
    head = struct.pack("<HHH", 92, 52, 0) + "VS_VERSION_INFO\0".encode("utf-16-le")
    head += bytes(40 - len(head))
    fixed = struct.pack("<III", signature, 0x00010000, (major << 16) | minor)
    return head + fixed + bytes(92 - len(head) - len(fixed))


def versioned_exe(major, minor):
    """An executable whose only resource says it is version `major.minor`."""
    return pe_with_resources({16: [(1, version_info(major, minor))]})


class VersionTest(unittest.TestCase):
    def test_the_file_version_is_read_from_the_version_resource(self):
        self.assertEqual(pe_icon.read_exe_version(versioned_exe(3, 202)), (3, 202))

    def test_without_a_version_resource_or_with_a_bad_one_there_is_none(self):
        bad = pe_with_resources({16: [(1, version_info(3, 202, signature=0))]})
        short = pe_with_resources({16: [(1, version_info(3, 202)[:40])]})
        for exe in (b"MZ engine", b"", bad, short, versioned_exe(3, 202)[:600]):
            self.assertIsNone(pe_icon.read_exe_version(exe))


if __name__ == "__main__":
    unittest.main()
