#!/usr/bin/env python3
"""Tests of tools/samples_notice.py."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import samples_notice  # noqa: E402


class NoticeTest(unittest.TestCase):
    def test_every_missing_sample_is_named_as_skipped(self):
        with tempfile.TemporaryDirectory() as tmp:
            text = samples_notice.notice(Path(tmp))
        self.assertIn("SKIPPED TESTS", text)
        for role in samples_notice.ROLES:
            self.assertIn(role, text)

    def test_one_missing_sample_is_the_only_one_named(self):
        with tempfile.TemporaryDirectory() as tmp:
            for role in ("sample_ja", "sample_en"):
                (Path(tmp) / role).mkdir()
            text = samples_notice.notice(Path(tmp))
        self.assertIn("(sample_v224)", text)

    def test_nothing_is_said_with_every_sample(self):
        with tempfile.TemporaryDirectory() as tmp:
            for role in samples_notice.ROLES:
                (Path(tmp) / role).mkdir()
            self.assertIsNone(samples_notice.notice(Path(tmp)))


if __name__ == "__main__":
    unittest.main()
