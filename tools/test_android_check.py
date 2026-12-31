#!/usr/bin/env python3
"""Tests of android_check.py: when it runs, which NDK it takes, and what it runs."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

import android_check


def package(name: str, *path_deps: str) -> dict:
    return {
        "name": name,
        "manifest_path": f"/w/crates/{name}/Cargo.toml",
        "dependencies": [{"name": dep, "path": f"/w/crates/{dep}"} for dep in path_deps] + [{"name": "libc"}],
    }


METADATA = {
    "workspace_root": "/w",
    "packages": [
        package("wolf-android", "wolf-host"),
        package("wolf-host", "wolf-core"),
        package("wolf-core"),
        package("wolf-desktop", "wolf-host"),
    ],
}


class Needed(unittest.TestCase):
    def test_a_change_to_the_crate_or_one_it_uses_needs_the_check(self) -> None:
        dirs = android_check.crate_dirs(METADATA)
        self.assertEqual(dirs, {"crates/wolf-android", "crates/wolf-host", "crates/wolf-core"})
        for path in ("crates/wolf-android/src/lib.rs", "crates/wolf-core/src/a.rs", "Cargo.lock"):
            self.assertTrue(android_check.touches([path], dirs), path)

    def test_another_front_end_does_not(self) -> None:
        dirs = android_check.crate_dirs(METADATA)
        self.assertFalse(android_check.touches(["crates/wolf-desktop/src/lib.rs", "README.md"], dirs))


class Ndk(unittest.TestCase):
    def test_the_newest_ndk_under_android_home_is_taken_unless_one_is_named(self) -> None:
        with tempfile.TemporaryDirectory() as home:
            for version in ("9.0.1", "28.2.13676358", "27.0.0"):
                (Path(home) / "ndk" / version).mkdir(parents=True)
            found = android_check.find_ndk({"ANDROID_HOME": home})
            self.assertEqual(found and found.name, "28.2.13676358")
            named = str(Path(home) / "ndk" / "27.0.0")
            found = android_check.find_ndk({"ANDROID_HOME": home, "ANDROID_NDK_HOME": named})
            self.assertEqual(found, Path(named))

    def test_no_sdk_means_no_ndk(self) -> None:
        with tempfile.TemporaryDirectory() as home:
            self.assertIsNone(android_check.find_ndk({"ANDROID_HOME": home}))
        self.assertIsNone(android_check.find_ndk({}))


class Job(unittest.TestCase):
    def test_the_commands_are_the_ones_ci_runs(self) -> None:
        workflow = (android_check.ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        job = workflow.split("\n  android-check:\n", 1)[1].split("\n  boundary-lint:", 1)[0]
        ran = [line.split("run: ", 1)[1].strip() for line in job.splitlines() if "run: cargo " in line]
        self.assertEqual(ran, [" ".join(command) for command in android_check.COMMANDS])


if __name__ == "__main__":
    unittest.main()
