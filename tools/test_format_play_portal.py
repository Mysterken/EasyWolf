#!/usr/bin/env python3
"""Unit tests for tools/format_play_portal.py."""

import pathlib
import shutil
import sys
import tempfile
import unittest

Path = pathlib.Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from format_play_portal import format_play_html  # noqa: E402


class TestFormatPlayPortal(unittest.TestCase):

    def test_the_overlay_starts_under_the_nav_as_the_game_does(self):
        """The player draws its quick bar at the overlay's top edge."""
        temp_dir = Path(tempfile.mkdtemp(prefix="play_test_"))
        try:
            index_html = temp_dir / "index.html"
            index_html.write_text("<head></head><body></body>", encoding="utf-8")
            self.assertTrue(format_play_html(index_html))
            content = index_html.read_text(encoding="utf-8")
            rule = content.split("#wolf-overlay {", 1)[1].split("}", 1)[0]
            self.assertIn("top: 46px !important", rule)
            self.assertIn("height: calc(100% - 46px) !important", rule)
        finally:
            shutil.rmtree(temp_dir)

    def test_format_play_html(self):
        temp_dir = Path(tempfile.mkdtemp(prefix="play_test_"))
        try:
            index_html = temp_dir / "index.html"
            index_html.write_text("""<!DOCTYPE html>
<html>
<head><title>Wolf Web</title></head>
<body>
<div id="dropzone">Drop here</div>
<canvas id="wolf-canvas"></canvas>
</body>
</html>""", encoding="utf-8")

            success = format_play_html(index_html)
            self.assertTrue(success)

            content = index_html.read_text(encoding="utf-8")
            self.assertIn("easywolf-global-nav", content)
            self.assertIn("Play Online", content)
            self.assertIn("easywolf-nav.css", content)
            self.assertIn("calc(100vh - 46px)", content)

            # Idempotency check: running twice shouldn't duplicate nav
            success2 = format_play_html(index_html)
            self.assertTrue(success2)
            content2 = index_html.read_text(encoding="utf-8")
            self.assertEqual(content2.count("easywolf-global-nav"), 1)
        finally:
            shutil.rmtree(temp_dir)


if __name__ == "__main__":
    unittest.main()
