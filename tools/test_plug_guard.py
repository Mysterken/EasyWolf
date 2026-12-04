#!/usr/bin/env python3
# tools/test_plug_guard.py
# Tests of the plug guard of .githooks/pre-commit: while .cargo/config.toml holds a plug block
# (tools/plug.py), a commit that stages Cargo.lock, .cargo/ or plugins/, or adds a line naming
# the plugged folder, is refused; without a block nothing changes. Each test commits in a
# throwaway repository that uses a copy of the hook.
#
#   python3 -m unittest tools/test_plug_guard.py        (or `just test-tools`)
import pathlib
import shutil
import subprocess
import tempfile
import unittest

HOOKS = pathlib.Path(__file__).resolve().parent.parent / ".githooks"
BLOCK = """# >>> plugin demo-thing
# Managed by `just plug`; remove with `just unplug`.
[patch."file:///clone/crates/wolf-plugin"]
wolf-plugin = { path = "plugins/demo-thing" }
# <<< plugin
"""


class PlugGuardTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.git("init", "-q")
        self.git("config", "user.email", "guard@test.invalid")
        self.git("config", "user.name", "guard test")
        (self.root / ".githooks").mkdir()
        for hook in ("pre-commit", "commit-msg"):
            shutil.copy(HOOKS / hook, self.root / ".githooks" / hook)
        self.git("config", "core.hooksPath", ".githooks")
        self.write("README.md", "first\n")
        self.git("add", "README.md")
        self.git("commit", "-q", "-m", "chore: first")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *args):
        return subprocess.run(
            ["git", "-C", str(self.root), *args], capture_output=True, text=True
        )

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def plugged(self):
        self.write(".cargo/config.toml", "[build]\nincremental = true\n\n" + BLOCK)

    def commit(self, *paths, message="chore: change"):
        self.git("add", "-f", *paths)
        return self.git("commit", "-q", "-m", message)

    def test_unplugged_commit_of_cargo_lock_passes(self):
        self.write("Cargo.lock", "version = 4\n")
        self.assertEqual(self.commit("Cargo.lock").returncode, 0)

    def test_plugged_commit_staging_cargo_lock_is_refused(self):
        self.plugged()
        self.write("Cargo.lock", "version = 4\n")
        self.assertNotEqual(self.commit("Cargo.lock").returncode, 0)

    def test_plugged_commit_staging_plugins_or_cargo_dir_is_refused(self):
        self.plugged()
        self.write("plugins/demo-thing/Cargo.toml", "[package]\n")
        self.assertNotEqual(self.commit("plugins/demo-thing/Cargo.toml").returncode, 0)
        self.git("reset", "-q")
        self.assertNotEqual(self.commit(".cargo/config.toml").returncode, 0)

    def test_plugged_commit_adding_the_plugin_name_is_refused(self):
        self.plugged()
        for spelling in ["use demo_thing;", "see Demo-Thing here", "DEMO_THING"]:
            self.write("notes.txt", spelling + "\n")
            self.assertNotEqual(self.commit("notes.txt").returncode, 0, spelling)
            self.git("reset", "-q")

    def test_plugged_commit_of_unrelated_change_passes(self):
        self.plugged()
        self.write("README.md", "second\n")
        self.assertEqual(self.commit("README.md").returncode, 0)

    def test_plugged_commit_removing_a_line_with_the_name_passes(self):
        self.write("notes.txt", "demo-thing was here\n")
        self.assertEqual(self.commit("notes.txt").returncode, 0)
        self.plugged()
        self.write("notes.txt", "")
        self.assertEqual(self.commit("notes.txt").returncode, 0)

    def test_plugged_commit_adding_a_file_named_after_it_is_refused(self):
        self.plugged()
        self.write("docs/Demo_Thing-notes.md", "nothing to see\n")
        self.assertNotEqual(self.commit("docs/Demo_Thing-notes.md").returncode, 0)

    def test_plugged_commit_message_naming_it_is_refused(self):
        self.plugged()
        self.write("README.md", "second\n")
        refused = self.commit("README.md", message="fix(host): let demo_thing read more")
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("just unplug", refused.stderr)
        self.assertEqual(self.commit("README.md", message="fix(host): read more").returncode, 0)

    def test_unplugged_commit_message_naming_it_passes(self):
        self.write("README.md", "second\n")
        self.assertEqual(
            self.commit("README.md", message="fix(host): let demo_thing read more").returncode, 0
        )

    def test_refusal_message_says_unplug_commit_replug(self):
        self.plugged()
        self.write("Cargo.lock", "version = 4\n")
        message = self.commit("Cargo.lock").stderr
        self.assertIn("demo-thing", message)
        self.assertIn("just unplug", message)
        self.assertIn("just plug", message)


if __name__ == "__main__":
    unittest.main()
