#!/usr/bin/env python3
"""
tools/test_compress_release.py

Unit tests for tools/compress_release.py.
"""

import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import compress_release as cr


def create_test_png(width=8, height=8, compress_level=0) -> bytes:
    """Creates a valid synthetic PNG with given zlib compression level."""
    sig = b"\x89PNG\r\n\x1a\n"
    # IHDR
    ihdr_payload = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    body_ihdr = b"IHDR" + ihdr_payload
    ihdr = (
        struct.pack(">I", len(ihdr_payload))
        + body_ihdr
        + struct.pack(">I", zlib.crc32(body_ihdr))
    )

    # Raw RGBA scanlines with filter byte 0
    stride = width * 4
    raw_data = bytearray()
    for y in range(height):
        raw_data.append(0)  # Filter None
        raw_data.extend(b"\xff\x00\x00\xff" * width)  # Red pixels

    idat_payload = zlib.compress(bytes(raw_data), level=compress_level)
    body_idat = b"IDAT" + idat_payload
    idat = (
        struct.pack(">I", len(idat_payload))
        + body_idat
        + struct.pack(">I", zlib.crc32(body_idat))
    )

    body_iend = b"IEND"
    iend = struct.pack(">I", 0) + body_iend + struct.pack(">I", zlib.crc32(body_iend))

    return sig + ihdr + idat + iend


class TestCompressRelease(unittest.TestCase):
    def test_profiles_defined(self):
        self.assertIn("none", cr.PROFILES)
        self.assertIn("lossless", cr.PROFILES)
        self.assertIn("balanced", cr.PROFILES)
        self.assertIn("lossy", cr.PROFILES)

    def test_recompress_png_non_png(self):
        junk = b"NOT A PNG FILE"
        self.assertEqual(cr.recompress_png_zlib(junk), junk)

    def test_recompress_png_zlib_reduces_size(self):
        # Level 0 (uncompressed IDAT) should recompress to much smaller size
        uncompressed_png = create_test_png(width=16, height=16, compress_level=0)
        recompressed = cr.recompress_png_zlib(uncompressed_png)
        self.assertLess(len(recompressed), len(uncompressed_png))
        # Ensure it is still a valid PNG starting with signature
        self.assertTrue(recompressed.startswith(cr.PNG_SIGNATURE))
        self.assertIn(b"IEND", recompressed)

    def test_recompress_png_already_optimal(self):
        optimal_png = create_test_png(width=4, height=4, compress_level=9)
        result = cr.recompress_png_zlib(optimal_png)
        # Should not make it larger
        self.assertLessEqual(len(result), len(optimal_png))

    def test_optimize_assets_none_profile(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            test_file = folder / "test.png"
            test_file.write_bytes(create_test_png(8, 8, 0))
            stats = cr.optimize_assets(folder, profile="none")
            self.assertEqual(stats["files_optimized"], 0)
            self.assertEqual(stats["bytes_saved"], 0)

    def test_optimize_assets_lossless_profile(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            img1 = folder / "img1.png"
            img1.write_bytes(create_test_png(16, 16, 0))
            img2 = folder / "TileSet_test.png"
            img2.write_bytes(create_test_png(16, 16, 0))

            before_size = cr.total_dir_size(folder)
            stats = cr.optimize_assets(folder, profile="lossless", log=lambda _: None)
            after_size = cr.total_dir_size(folder)

            self.assertGreater(stats["files_optimized"], 0)
            self.assertLess(after_size, before_size)
            self.assertEqual(stats["bytes_saved"], before_size - after_size)

    def test_optimize_assets_invalid_profile(self):
        with tempfile.TemporaryDirectory() as td:
            with self.assertRaises(ValueError):
                cr.optimize_assets(Path(td), profile="invalid_mode")


if __name__ == "__main__":
    unittest.main()
