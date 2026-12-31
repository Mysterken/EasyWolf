#!/usr/bin/env python3
"""Tests for tools/lint_exec_bits.py."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lint_exec_bits  # noqa: E402


class ExecBitsTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        self.git("init", "--quiet")

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

    def add(self, name, text, executable=False):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        self.git("add", name)
        self.git("update-index", "--chmod=+x" if executable else "--chmod=-x", name)

    def test_scripts_without_the_bit_are_named(self):
        self.add("a.sh", "echo\n")
        self.add("tool.py", "#!/usr/bin/env python3\n")
        self.add("spaced", "#! /bin/sh\n")
        self.add(".githooks/pre-push", "exit 0\n")
        self.assertEqual(
            sorted(lint_exec_bits.not_executable(self.root)),
            [".githooks/pre-push", "a.sh", "spaced", "tool.py"],
        )

    def test_executable_scripts_and_other_files_pass(self):
        self.add("a.sh", "#!/bin/sh\n", executable=True)
        self.add("lib.rs", "#![no_main]\n")
        self.add("module.py", "import sys\n")
        self.assertEqual(lint_exec_bits.not_executable(self.root), [])


if __name__ == "__main__":
    unittest.main()
