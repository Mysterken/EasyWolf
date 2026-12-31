#!/usr/bin/env python3
# Tests of tools/plug.py (`just plug`, `just unplug`, `just plugged`): the managed block in
# .cargo/config.toml, the choice and check of the plugin folder, the stale state, and the
# git hooks it turns on. The stub's source URL is injected, so no test runs cargo.
#
#   python3 -m unittest tools/test_plug.py        (or `just test-tools`)
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import plug  # noqa: E402

URL = "file:///clone/crates/wolf-plugin"
MOVED_URL = "file:///moved/crates/wolf-plugin"
MACHINE = """[build]
incremental = true

[target.x86_64-unknown-linux-gnu]
rustflags = ["-C", "linker=clang"]
"""


def symlinks_work():
    """Whether this account may create symbolic links (Windows asks for Developer Mode or an
    elevated shell)."""
    with tempfile.TemporaryDirectory() as folder:
        try:
            os.symlink(folder, os.path.join(folder, "link"), target_is_directory=True)
        except (OSError, NotImplementedError):
            return False
    return True


needs_symlinks = unittest.skipUnless(symlinks_work(), "symbolic links cannot be created here")


class PlugTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        # The long, resolved spelling: a Windows temp folder may come as an 8.3 short name
        # (`USER~1`), which is not how Cargo spells the file URL of a path inside it.
        self.root = pathlib.Path(os.path.realpath(self.tmp.name))
        (self.root / "crates" / "wolf-plugin").mkdir(parents=True)
        self.config = self.root / ".cargo" / "config.toml"

    def tearDown(self):
        self.tmp.cleanup()

    def add_plugin(self, name, package="wolf-plugin"):
        folder = self.root / "plugins" / name
        folder.mkdir(parents=True)
        (folder / "Cargo.toml").write_text(
            f'[package]\nname = "{package}"\nversion = "0.1.0"\n\n[workspace]\n'
        )
        return folder

    def test_plug_creates_config_when_missing(self):
        self.add_plugin("demo")
        message = plug.plug(self.root, "demo", url=URL)
        text = self.config.read_text()
        self.assertEqual(
            text,
            "# >>> plugin demo\n"
            "# Managed by `just plug`; remove with `just unplug`.\n"
            f'[patch."{URL}"]\n'
            'wolf-plugin = { path = "plugins/demo" }\n'
            "# <<< plugin\n",
        )
        self.assertEqual(message, "plugged: demo")

    def test_plug_is_idempotent_and_unplug_restores_bytes(self):
        self.add_plugin("demo")
        self.config.parent.mkdir()
        self.config.write_bytes(MACHINE.encode())
        plug.plug(self.root, "demo", url=URL)
        plug.plug(self.root, "demo", url=URL)
        text = self.config.read_text()
        self.assertEqual(text.count("# >>> plugin"), 1)
        self.assertTrue(text.startswith(MACHINE))
        self.assertEqual(plug.unplug(self.root), "unplugged: demo")
        self.assertEqual(self.config.read_bytes(), MACHINE.encode())
        self.assertEqual(plug.unplug(self.root), "not plugged")
        self.assertEqual(self.config.read_bytes(), MACHINE.encode())

    def test_unplug_removes_a_config_that_held_only_the_block(self):
        self.add_plugin("demo")
        plug.plug(self.root, "demo", url=URL)
        plug.unplug(self.root)
        self.assertFalse(self.config.exists())

    def test_plug_without_name_uses_the_only_folder(self):
        self.add_plugin("demo")
        self.assertEqual(plug.plug(self.root, None, url=URL), "plugged: demo")

    def test_plug_without_name_refuses_two_folders(self):
        self.add_plugin("one")
        self.add_plugin("two")
        with self.assertRaises(plug.PlugError) as caught:
            plug.plug(self.root, None, url=URL)
        self.assertIn("one, two", str(caught.exception))
        self.assertFalse(self.config.exists())

    def test_plug_without_name_refuses_an_empty_plugins_folder(self):
        with self.assertRaises(plug.PlugError):
            plug.plug(self.root, None, url=URL)

    def test_plug_refuses_a_folder_whose_package_is_not_wolf_plugin(self):
        self.add_plugin("demo", package="something-else")
        with self.assertRaises(plug.PlugError) as caught:
            plug.plug(self.root, "demo", url=URL)
        self.assertIn("wolf-plugin", str(caught.exception))
        self.assertFalse(self.config.exists())

    def test_plug_refuses_a_missing_folder(self):
        with self.assertRaises(plug.PlugError):
            plug.plug(self.root, "absent", url=URL)

    def test_plug_accepts_a_folder_name_with_spaces(self):
        self.add_plugin("my plugin")
        plug.plug(self.root, "my plugin", url=URL)
        self.assertIn('path = "plugins/my plugin"', self.config.read_text())

    def test_status_reports_unplugged_folder(self):
        self.add_plugin("demo")
        self.assertEqual(
            plug.status(self.root, url=URL), "not plugged (plugins/ holds: demo)"
        )
        (self.root / "plugins" / "demo").rename(self.root / "elsewhere")
        self.assertEqual(plug.status(self.root, url=URL), "not plugged")

    def test_stale_block_is_reported_and_replugged(self):
        self.add_plugin("demo")
        plug.plug(self.root, "demo", url=URL)
        self.assertEqual(plug.status(self.root, url=URL), "plugged: demo")
        self.assertEqual(
            plug.status(self.root, url=MOVED_URL), "stale: demo (run just plug)"
        )
        plug.plug(self.root, None, url=MOVED_URL)
        self.assertIn(MOVED_URL, self.config.read_text())
        self.assertNotIn(URL + '"', self.config.read_text())
        self.assertEqual(plug.status(self.root, url=MOVED_URL), "plugged: demo")

    def test_a_plugged_folder_that_is_gone_is_stale(self):
        folder = self.add_plugin("demo")
        plug.plug(self.root, "demo", url=URL)
        (folder / "Cargo.toml").unlink()
        folder.rmdir()
        self.assertEqual(
            plug.status(self.root, url=URL), "stale: demo (run just plug)"
        )

    def test_plug_without_name_keeps_the_plugged_one(self):
        self.add_plugin("one")
        plug.plug(self.root, "one", url=URL)
        self.add_plugin("two")
        self.assertEqual(plug.plug(self.root, None, url=URL), "plugged: one")

    def share_cargo_folder(self):
        """`.cargo` as a link to another checkout's, as a worktree set-up may make it."""
        other = pathlib.Path(self.tmp.name + "-other") / ".cargo"
        other.mkdir(parents=True)
        (other / "config.toml").write_bytes(MACHINE.encode())
        (self.root / ".cargo").symlink_to(other)
        self.addCleanup(lambda: __import__("shutil").rmtree(other.parent))
        return other / "config.toml"

    @needs_symlinks
    def test_plug_refuses_a_cargo_folder_shared_through_a_link(self):
        self.add_plugin("demo")
        shared = self.share_cargo_folder()
        with self.assertRaises(plug.PlugError) as caught:
            plug.plug(self.root, "demo", url=URL)
        self.assertIn("shared", str(caught.exception))
        self.assertEqual(shared.read_bytes(), MACHINE.encode())

    @needs_symlinks
    def test_unplug_refuses_a_cargo_folder_shared_through_a_link(self):
        shared = self.share_cargo_folder()
        shared.write_text(MACHINE + plug.render_block("demo", URL))
        before = shared.read_bytes()
        with self.assertRaises(plug.PlugError):
            plug.unplug(self.root)
        self.assertEqual(shared.read_bytes(), before)

    @needs_symlinks
    def test_status_reports_a_shared_cargo_folder(self):
        self.share_cargo_folder()
        self.assertIn("shared", plug.status(self.root, url=URL))

    def test_stub_url_is_read_offline_without_touching_the_config(self):
        """Read from the stub alone: no fetch (a fresh Cargo home), no lock written, and the
        config, a broken plug block included, never rewritten."""
        stub = self.root / "crates" / "wolf-plugin"
        (stub / "src").mkdir()
        (stub / "src" / "lib.rs").write_text("")
        (stub / "Cargo.toml").write_text(
            '[package]\nname = "wolf-plugin"\nversion = "0.1.0"\nedition = "2021"\n\n'
            '[dependencies]\nabsent = { path = "../absent" }\n'
        )
        self.config.parent.mkdir()
        self.config.write_text(MACHINE + plug.render_block("gone", MOVED_URL))
        before = self.config.read_bytes()
        home = pathlib.Path(self.tmp.name) / "cargo-home"
        with unittest.mock.patch.dict(os.environ, {"CARGO_HOME": str(home)}):
            url = plug.stub_source_url(self.root)
        self.assertEqual(url, stub.resolve().as_uri())
        self.assertEqual(self.config.read_bytes(), before)
        self.assertFalse((stub / "Cargo.lock").exists())

    def test_stub_url_of_a_cargo_package_id(self):
        self.assertEqual(
            plug.url_of_package_id("path+file:///a%20b/crates/wolf-plugin#wolf-plugin@0.1.0"),
            "file:///a%20b/crates/wolf-plugin",
        )
        self.assertEqual(
            plug.url_of_package_id("path+file:///C:/x/crates/wolf-plugin#0.1.0"),
            "file:///C:/x/crates/wolf-plugin",
        )


@needs_symlinks
class SharedWithWorktreesTest(unittest.TestCase):
    """A checkout whose `.cargo` other worktrees link to: a block there reaches their builds,
    where `plugins/<name>` does not exist, and Cargo refuses every command."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        # The long spelling, as in `PlugTest`: git prints the long name of a worktree, so a
        # short 8.3 temp name would not appear in the message the tests look for.
        base = pathlib.Path(os.path.realpath(self.tmp.name))
        self.root = base / "main"
        self.other = base / "other"
        git = ["git", "-c", "core.hooksPath=/dev/null", "-c", "user.name=t", "-c", "user.email=t@t"]
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        subprocess.run(git + ["-C", str(self.root), "commit", "-q", "--allow-empty", "-m", "x"], check=True)
        subprocess.run(
            git + ["-C", str(self.root), "worktree", "add", "-q", str(self.other)], check=True
        )
        (self.root / ".cargo").mkdir()
        self.config = self.root / ".cargo" / "config.toml"
        self.config.write_bytes(MACHINE.encode())
        (self.other / ".cargo").symlink_to(self.root / ".cargo")
        folder = self.root / "plugins" / "demo"
        folder.mkdir(parents=True)
        (folder / "Cargo.toml").write_text('[package]\nname = "wolf-plugin"\nversion = "0.1.0"\n')

    def tearDown(self):
        self.tmp.cleanup()

    def test_plug_refuses_a_cargo_folder_other_worktrees_link_to(self):
        with self.assertRaises(plug.PlugError) as caught:
            plug.plug(self.root, "demo", url=URL)
        self.assertIn(str(self.other), str(caught.exception))
        self.assertEqual(self.config.read_bytes(), MACHINE.encode())

    def test_plug_goes_on_once_the_worktree_has_its_own(self):
        (self.other / ".cargo").unlink()
        (self.other / ".cargo").mkdir()
        self.assertEqual(plug.plug(self.root, "demo", url=URL), "plugged: demo")

    def test_status_names_the_worktrees_a_block_reaches(self):
        self.config.write_text(MACHINE + plug.render_block("demo", URL))
        self.assertIn(str(self.other), plug.status(self.root, url=URL))
        self.assertEqual(plug.unplug(self.root), "unplugged: demo")


class LockfileTest(unittest.TestCase):
    """Plugged, Cargo rewrites Cargo.lock for the plugin's dependencies; git must not see it."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.git("init", "-q")
        (self.root / "crates" / "wolf-plugin").mkdir(parents=True)
        folder = self.root / "plugins" / "demo"
        folder.mkdir(parents=True)
        (folder / "Cargo.toml").write_text('[package]\nname = "wolf-plugin"\nversion = "0.1.0"\n')
        (self.root / ".gitignore").write_text("/plugins/\n/.cargo/\n")
        (self.root / "Cargo.lock").write_text("version = 4\n")
        self.git("add", ".")
        self.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.root), *args], capture_output=True, text=True)

    def dirty(self):
        return self.git("status", "--short", "--untracked-files=no").stdout.strip()

    def test_plugged_lock_changes_are_hidden_from_git(self):
        plug.plug(self.root, "demo", url=URL)
        (self.root / "Cargo.lock").write_text("version = 4\n# plugin deps\n")
        self.assertEqual(self.dirty(), "")

    def test_unplug_shows_a_changed_lock_again(self):
        plug.plug(self.root, "demo", url=URL)
        (self.root / "Cargo.lock").write_text("version = 4\n# plugin deps\n")
        message = plug.unplug(self.root)
        self.assertIn("git checkout Cargo.lock", message)
        self.assertEqual(self.dirty(), "M Cargo.lock")

    def test_unplug_with_an_unchanged_lock_says_nothing_more(self):
        plug.plug(self.root, "demo", url=URL)
        self.assertEqual(plug.unplug(self.root), "unplugged: demo")
        self.assertEqual(self.dirty(), "")

    def test_a_checkout_without_git_or_lock_still_plugs(self):
        (self.root / "Cargo.lock").unlink()
        self.git("rm", "-q", "--cached", "Cargo.lock")
        self.assertEqual(plug.plug(self.root, "demo", url=URL), "plugged: demo")
        self.assertEqual(plug.unplug(self.root), "unplugged: demo")


class HooksTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)

    def tearDown(self):
        self.tmp.cleanup()

    def hooks_path(self):
        found = subprocess.run(
            ["git", "-C", str(self.root), "config", "--get", "core.hooksPath"],
            capture_output=True,
            text=True,
        )
        return found.stdout.strip()

    def test_plug_sets_hooks_path_when_unset(self):
        self.assertEqual(plug.ensure_hooks(self.root), "git hooks: turned on (.githooks)")
        self.assertEqual(self.hooks_path(), ".githooks")

    def test_plug_keeps_a_hooks_path_already_set(self):
        subprocess.run(
            ["git", "-C", str(self.root), "config", "core.hooksPath", ".git/local-hooks"],
            check=True,
        )
        self.assertIsNone(plug.ensure_hooks(self.root))
        self.assertEqual(self.hooks_path(), ".git/local-hooks")


if __name__ == "__main__":
    unittest.main()
