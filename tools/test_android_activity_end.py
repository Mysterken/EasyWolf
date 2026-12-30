#!/usr/bin/env python3
# What a destroyed activity does (crates/wolf-android): the restart rule, run as the Java it is,
# and the two things only the sources can show off a device. A destroy that the native side does
# not hear of leaves the main thread waiting in `onDestroy` for ever.
#
#   python3 tools/test_android_activity_end.py

import pathlib
import re
import shutil
import subprocess
import tempfile
import unittest

ANDROID = pathlib.Path(__file__).resolve().parent.parent / "crates" / "wolf-android"
JAVA = ANDROID / "java" / "com" / "easywolf" / "player"

HARNESS = """
package com.easywolf.player;

public class Harness {
    public static void main(String[] args) {
        long gap = RestartRule.GAP_MS;
        check("a relaunch in front", RestartRule.restarts(true, false, true, 100000, 0), true);
        check("a relaunch just after boot", RestartRule.restarts(true, false, true, 10, 0), true);
        check("a finish", RestartRule.restarts(true, true, true, 100000, 0), false);
        check("a destroy that relaunches nothing",
                RestartRule.restarts(false, false, true, 100000, 0), false);
        check("a relaunch behind another app",
                RestartRule.restarts(true, false, false, 100000, 0), false);
        check("a second one at once",
                RestartRule.restarts(true, false, true, 100000 + gap - 1, 100000), false);
        check("one after the gap",
                RestartRule.restarts(true, false, true, 100000 + gap, 100000), true);
        check("one after a reboot", RestartRule.restarts(true, false, true, 500, 100000), true);
    }

    private static void check(String what, boolean got, boolean wanted) {
        if (got != wanted) {
            throw new AssertionError(what + ": " + got);
        }
    }
}
"""

# Every kind a manifest built against Android 14 can name.
CONFIG_KINDS = """mcc mnc locale touchscreen keyboard keyboardHidden navigation orientation
screenLayout uiMode screenSize smallestScreenSize density layoutDirection colorMode fontScale
grammaticalGender fontWeightAdjustment""".split()


class RestartRule(unittest.TestCase):
    @unittest.skipUnless(shutil.which("javac") and shutil.which("java"), "no JDK")
    def test_the_rule(self):
        with tempfile.TemporaryDirectory() as folder:
            harness = pathlib.Path(folder) / "Harness.java"
            harness.write_text(HARNESS, encoding="utf-8")
            subprocess.run(
                ["javac", "-d", folder, str(JAVA / "RestartRule.java"), str(harness)],
                check=True, cwd=folder)
            subprocess.run(
                ["java", "-cp", folder, "com.easywolf.player.Harness"], check=True, cwd=folder)


class TheSources(unittest.TestCase):
    def test_on_destroy_tells_the_native_side_and_starts_the_limit_before_it_waits(self):
        activity = (JAVA / "EasyWolfActivity.java").read_text(encoding="utf-8")
        body = re.search(r"void onDestroy\(\) \{(.*?)\n    \}", activity, re.DOTALL).group(1)
        waits = body.index("super.onDestroy();")
        self.assertLess(body.index("ending = true;"), waits)
        self.assertLess(body.index("ProcessEnd.begin(this);"), waits)

    def test_the_activity_keeps_every_configuration_change_it_can_name(self):
        manifest = (ANDROID / "Cargo.toml").read_text(encoding="utf-8")
        named = re.search(r'^config_changes = "([^"]*)"', manifest, re.MULTILINE).group(1)
        self.assertEqual(sorted(named.split("|")), sorted(CONFIG_KINDS))


if __name__ == "__main__":
    unittest.main()
