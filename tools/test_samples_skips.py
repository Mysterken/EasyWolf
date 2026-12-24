#!/usr/bin/env python3
"""
tools/test_samples_skips.py

tools/test_samples.sh must never say that no test was skipped without having checked. The script
runs here on a made-up test log: `cargo` and the sample check are stand-ins.
"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALL_RAN = "every test ran, none skipped"
RESULT = "test result: ok. 1 passed; 0 failed; 0 ignored\n"


def find_bash() -> tuple[str, str]:
    """(bash, the folder of its tools). On Windows the one of Git, not a `bash` of the system."""
    if os.name != "nt":
        return shutil.which("bash"), "/usr/bin:/bin"
    for folder in Path(shutil.which("git")).parents:
        if (folder / "usr" / "bin" / "bash.exe").is_file():
            return str(folder / "usr" / "bin" / "bash.exe"), str(folder / "usr" / "bin")
    raise unittest.SkipTest("no bash of Git")


class SkipCheckTest(unittest.TestCase):
    def run_script(self, log: str, allowed: str = "^skipped: no SoundFont$\n"):
        bash, tools = find_bash()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tools").mkdir()
            shutil.copy(ROOT / "tools" / "test_samples.sh", root / "tools")
            for role in ("sample_ja", "sample_en", "sample_v224"):
                (root / ".targets" / "fixtures" / role).mkdir(parents=True)
            (root / "log.txt").write_bytes(log.encode())
            (root / "tools" / "samples_allowed_skips.txt").write_bytes(allowed.encode())
            (root / "tools" / "setup_samples.py").write_bytes(b"")
            (root / "tools" / "cargo-slot.sh").write_bytes(b"#!/bin/sh\ncat log.txt\n")
            os.chmod(root / "tools" / "cargo-slot.sh", 0o755)
            # A `sort` that is not the Unix one comes first, as Windows' own does in a shell
            # started from PowerShell.
            (root / "bin").mkdir()
            (root / "bin" / "sort").write_bytes(b"#!/bin/sh\necho 'not this sort' >&2\nexit 1\n")
            os.chmod(root / "bin" / "sort", 0o755)
            env = dict(os.environ)
            env.pop("SAMPLES_LOG", None)
            env["PATH"] = os.pathsep.join([str(root / "bin"), *tools.split(":" if os.name != "nt" else ";"),
                                           env.get("PATH", "")])
            return subprocess.run(
                [bash, "tools/test_samples.sh"], cwd=root, env=env, capture_output=True, text=True
            )

    def test_a_skip_that_is_not_allowed_fails_the_run(self):
        done = self.run_script("test a ... skipped: fixture x is not frozen\n" + RESULT)
        self.assertEqual(done.returncode, 1, done.stderr)
        self.assertIn("skipped: fixture x is not frozen", done.stderr)
        self.assertNotIn(ALL_RAN, done.stdout)

    def test_allowed_skips_pass(self):
        done = self.run_script("skipped: no SoundFont\n" + RESULT)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn(ALL_RAN, done.stdout)

    def test_a_pattern_that_cannot_be_used_fails_the_run(self):
        done = self.run_script("skipped: something\n" + RESULT, allowed="(\n")
        self.assertNotEqual(done.returncode, 0)
        self.assertNotIn(ALL_RAN, done.stdout)

    def test_a_log_without_a_test_result_fails_the_run(self):
        done = self.run_script("")
        self.assertNotEqual(done.returncode, 0)
        self.assertNotIn(ALL_RAN, done.stdout)


if __name__ == "__main__":
    unittest.main()
