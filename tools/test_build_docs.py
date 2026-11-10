#!/usr/bin/env python3
"""Unit tests for tools/build_docs.py."""

import argparse
import pathlib
import sys
import unittest
from unittest.mock import patch

Path = pathlib.Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from build_docs import get_build_env, parse_args  # noqa: E402


class TestBuildDocs(unittest.TestCase):

    def test_get_build_env(self):
        env = get_build_env()
        self.assertIn("PATH", env)
        path = env["PATH"]
        self.assertIn(".cargo/bin", path)
        self.assertIn(".local/bin", path)

    def test_parse_args_defaults(self):
        with patch("sys.argv", ["build_docs.py"]):
            args = parse_args()
            self.assertFalse(args.no_wasm)
            self.assertFalse(args.no_api)
            self.assertFalse(args.no_coverage)
            self.assertFalse(args.coverage)
            self.assertFalse(args.fast)
            self.assertFalse(args.serve)
            self.assertEqual(args.port, 8080)

    def test_parse_args_custom(self):
        with patch("sys.argv", ["build_docs.py", "--fast", "--serve", "--port", "9090"]):
            args = parse_args()
            self.assertTrue(args.fast)
            self.assertTrue(args.serve)
            self.assertEqual(args.port, 9090)


if __name__ == "__main__":
    unittest.main()
