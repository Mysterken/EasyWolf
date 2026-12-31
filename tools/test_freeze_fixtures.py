#!/usr/bin/env python3
"""
tools/test_freeze_fixtures.py

Tests for tools/freeze_fixtures.py on a small made-up `.targets` folder: what a freeze copies,
that the copies cannot be written, that a refresh and a verify do what they say, and that the
live source is never touched.
"""

import contextlib
import io
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import freeze_fixtures as ff  # noqa: E402

CONFIG = """
[live]
folders = ["live_game", "live_alias"]

[[role]]
name = "sample_role"
source = "live_game"
include = ["Data/**", "Game.exe", "goldens*/**"]
exclude = ["Data/skip_*"]

[[role]]
name = "other_role"
source = "live_other"
include = ["**"]
exclude = ["Save/**"]
"""


def run(*argv: str) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = ff.main(list(argv))
    return code, out.getvalue(), err.getvalue()


class FreezeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.cleanup)
        self.targets = Path(self.tmp.name) / ".targets"
        self.config = Path(self.tmp.name) / "fixtures.toml"
        self.config.write_text(CONFIG, encoding="utf-8")
        self.write("live_game/Data/a.dat", b"alpha")
        self.write("live_game/Data/skip_me.dat", b"skipped")
        self.write("live_game/Game.exe", b"exe")
        self.write("live_game/Save/System.sav", b"live save")
        self.write("live_game/goldens_x/t/out.txt", b"golden")
        self.write("live_other/Data/b.dat", b"beta")
        self.write("live_other/Save/c.sav", b"nope")
        self.fixtures = self.targets / "fixtures"

    def cleanup(self):
        for folder, _dirs, _files in os.walk(self.tmp.name):
            os.chmod(folder, os.stat(folder).st_mode | stat.S_IWUSR)
        self.tmp.cleanup()

    def write(self, relative: str, data: bytes) -> Path:
        path = self.targets / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def freeze(self, *extra: str) -> tuple[int, str, str]:
        return run("--config", str(self.config), "--targets", str(self.targets), *extra)

    def frozen(self) -> set[str]:
        return {
            p.relative_to(self.fixtures).as_posix()
            for p in self.fixtures.rglob("*")
            if p.is_file() and not p.name.startswith("MANIFEST")
        }

    def test_a_freeze_copies_what_the_role_includes_and_nothing_else(self):
        code, _, _ = self.freeze()
        self.assertEqual(code, 0)
        self.assertEqual(
            self.frozen(),
            {
                "sample_role/Data/a.dat",
                "sample_role/Game.exe",
                "sample_role/goldens_x/t/out.txt",
                "other_role/Data/b.dat",
            },
        )

    def test_the_copies_and_their_folders_cannot_be_written(self):
        self.freeze()
        file = self.fixtures / "sample_role/Data/a.dat"
        self.assertFalse(os.access(file, os.W_OK) and os.geteuid() != 0)
        for folder in (self.fixtures / "sample_role", self.fixtures / "sample_role/Data"):
            self.assertEqual(folder.stat().st_mode & 0o222, 0, folder)

    @unittest.skipIf(os.name == "nt", "a read-only folder does not stop file creation or deletion on Windows")
    def test_a_frozen_file_cannot_be_deleted_or_added_to_without_opening_the_folder(self):
        self.freeze()
        if os.geteuid() == 0:
            self.skipTest("root ignores the permission bits")
        with self.assertRaises(PermissionError):
            (self.fixtures / "sample_role/Game.exe").unlink()
        with self.assertRaises(PermissionError):
            (self.fixtures / "sample_role/Save").mkdir()

    def test_the_manifest_is_in_sha256sum_format(self):
        self.freeze()
        lines = (self.fixtures / ff.MANIFEST).read_text().splitlines()
        self.assertEqual(len(lines), 4)
        digest, _, path = lines[0].partition("  ")
        self.assertEqual(len(digest), 64)
        self.assertEqual(digest, ff.sha256_of(self.fixtures / path))
        stats = ff.read_stats(self.fixtures)
        self.assertEqual(stats["sample_role/Game.exe"][0], 3)

    def test_the_source_is_never_changed(self):
        before = {
            p: (p.read_bytes(), p.stat().st_mtime_ns)
            for p in (self.targets / "live_game").rglob("*")
            if p.is_file()
        }
        self.freeze()
        self.freeze("--refresh")
        after = {
            p: (p.read_bytes(), p.stat().st_mtime_ns)
            for p in (self.targets / "live_game").rglob("*")
            if p.is_file()
        }
        self.assertEqual(before, after)

    def test_a_second_freeze_keeps_the_frozen_files_even_when_the_source_moved_on(self):
        self.freeze()
        self.write("live_game/Data/a.dat", b"changed in the live folder")
        self.write("live_game/Data/new.dat", b"new")
        code, out, _ = self.freeze()
        self.assertEqual(code, 0)
        self.assertEqual((self.fixtures / "sample_role/Data/a.dat").read_bytes(), b"alpha")
        self.assertEqual((self.fixtures / "sample_role/Data/new.dat").read_bytes(), b"new")
        self.assertEqual(self.freeze("--verify")[0], 0)

    def test_a_refresh_replaces_only_the_named_role(self):
        self.freeze()
        self.write("live_game/Data/a.dat", b"second")
        self.write("live_other/Data/b.dat", b"second b")
        code, _, _ = self.freeze("--refresh", "sample_role")
        self.assertEqual(code, 0)
        self.assertEqual((self.fixtures / "sample_role/Data/a.dat").read_bytes(), b"second")
        self.assertEqual((self.fixtures / "other_role/Data/b.dat").read_bytes(), b"beta")
        self.assertEqual(self.freeze("--verify")[0], 0)

    def test_a_refresh_of_a_role_whose_source_is_gone_keeps_the_frozen_copy(self):
        self.freeze()
        os.rename(self.targets / "live_other", self.targets / "moved")
        code, _, err = self.freeze("--refresh", "other_role")
        self.assertEqual(code, 1)
        self.assertIn("live_other", err)
        self.assertEqual((self.fixtures / "other_role/Data/b.dat").read_bytes(), b"beta")

    def test_verify_names_an_edited_a_missing_and_an_unlisted_file(self):
        self.freeze()
        self.assertEqual(self.freeze("--verify")[0], 0)
        edited = self.fixtures / "sample_role/Data/a.dat"
        os.chmod(edited, 0o644)
        edited.write_bytes(b"ALPHA")
        os.chmod(edited.parent, 0o755)
        os.chmod(self.fixtures / "sample_role", 0o755)
        os.chmod(self.fixtures / "sample_role/Game.exe", 0o644)  # Windows will not delete a read-only file
        (self.fixtures / "sample_role/Game.exe").unlink()
        (edited.parent / "stray.dat").write_bytes(b"x")
        code, out, _ = self.freeze("--verify")
        self.assertEqual(code, 1)
        self.assertIn("changed: sample_role/Data/a.dat", out)
        self.assertIn("missing: sample_role/Game.exe", out)
        self.assertIn("not in the manifest: sample_role/Data/stray.dat", out)

    def test_verify_without_a_manifest_fails(self):
        self.targets.mkdir(exist_ok=True)
        code, _, err = self.freeze("--verify")
        self.assertEqual(code, 1)
        self.assertIn("no manifest", err)

    def test_usage_errors(self):
        self.assertEqual(self.freeze("sample_role")[0], 2)
        self.assertEqual(self.freeze("--refresh", "no_such_role")[0], 2)
        self.assertEqual(run("--config", str(self.config), "--targets", str(self.targets / "x"))[0], 2)

    def test_a_role_named_like_a_live_folder_is_refused(self):
        self.config.write_text(CONFIG.replace('name = "other_role"', 'name = "live_alias"'))
        code, _, err = self.freeze()
        self.assertEqual(code, 2)
        self.assertIn("live_alias", err)

    def test_a_symbolic_link_inside_a_game_is_not_followed(self):
        outside = Path(self.tmp.name) / "outside.txt"
        outside.write_text("secret")
        os.symlink(outside, self.targets / "live_game/Data/link.dat")
        self.freeze()
        self.assertNotIn("sample_role/Data/link.dat", self.frozen())

    def test_the_patterns(self):
        match = lambda pattern, path: bool(ff.pattern_regex(pattern).match(path))  # noqa: E731
        self.assertTrue(match("Data/**", "Data/a/b.dat"))
        self.assertTrue(match("Data/*.dat", "Data/a.dat"))
        self.assertFalse(match("Data/*.dat", "Data/sub/a.dat"))
        self.assertTrue(match("goldens*/**", "goldens_x/t/out.txt"))
        self.assertFalse(match("Game.exe", "Game.exe.bak"))

    def test_the_committed_config_is_valid(self):
        roles, live = ff.load_config(ff.CONFIG)
        self.assertTrue(roles)
        self.assertTrue(live)
        for role in roles:
            self.assertNotIn(role.name, live)
            self.assertFalse(
                any(p.startswith("Save") for p in role.include), f"{role.name} includes a Save/"
            )


if __name__ == "__main__":
    unittest.main()
