#!/usr/bin/env python3
"""The crates that run for every video frame and sound sample are built for speed, not size."""

import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The decoders and the mixer a playing game spends its time in. A release builds everything for
# size except what is listed in the workspace manifest, so a new one is slow until added there.
HOT = (
    "rusty_h264-decoder",
    "rusty_h264-accel",
    "rusty_h264-common",
    "lewton",
    "ogg",
    "rodio",
    "rustysynth",
)


class ReleaseProfile(unittest.TestCase):
    def test_hot_crates_are_built_for_speed(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        packages = manifest["profile"]["release"]["package"]
        slow = [name for name in HOT if packages.get(name, {}).get("opt-level") != 3]
        self.assertEqual(slow, [])

    def test_the_listed_crates_are_still_built(self):
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
        built = {package["name"] for package in lock["package"]}
        self.assertEqual([name for name in HOT if name not in built], [])


if __name__ == "__main__":
    unittest.main()
