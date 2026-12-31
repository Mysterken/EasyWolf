#!/usr/bin/env python3
"""The committed blank projects are exactly what build_fixtures.py writes."""

import unittest

import build_fixtures as bf


class BuildFixturesTest(unittest.TestCase):
    def test_committed_fixtures_are_up_to_date(self):
        expected = bf.expected_files()
        for path, data in expected.items():
            with self.subTest(path=path.relative_to(bf.FIXTURES).as_posix()):
                self.assertEqual(path.read_bytes(), data)
        self.assertEqual(bf.stale_files(expected), [])


if __name__ == "__main__":
    unittest.main()
