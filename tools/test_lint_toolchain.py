#!/usr/bin/env python3
"""Tests for tools/lint_toolchain.py."""

import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lint_toolchain  # noqa: E402


class ToolchainTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        self.write("rust-toolchain.toml", 'channel = "2.3.4"\n')
        self.write("Cargo.toml", 'rust-version = "2.3"\n')
        self.write("crates/wolf-plugin/Cargo.toml", 'rust-version = "2.3"\n')
        self.write("Dockerfile", "ARG RUST_VERSION=2.3.4\n")
        self.write("README.md", "badge/rust-2.3%2B-orange\n")
        self.write("docs/public/tutorials/building_from_source.md", "uses **Rust 2.3.4**\n")

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def test_agreeing_places_pass(self):
        self.write(".github/workflows/a.yml", "- uses: dtolnay/rust-toolchain@abc # nightly\n")
        self.assertEqual(lint_toolchain.problems(self.root), [])

    def test_another_version_is_named(self):
        self.write("Dockerfile", "ARG RUST_VERSION=2.2.0\n")
        self.assertEqual(
            lint_toolchain.problems(self.root), ["Dockerfile: says Rust 2.2.0, expected 2.3.4"]
        )

    def test_a_stable_install_in_a_workflow_fails(self):
        self.write(".github/workflows/a.yml", "- uses: dtolnay/rust-toolchain@abc # stable\n")
        self.assertEqual(len(lint_toolchain.problems(self.root)), 1)


if __name__ == "__main__":
    unittest.main()
