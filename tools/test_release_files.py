#!/usr/bin/env python3
# Tests of tools/release_files.py, the rule of the Python packagers for saves and private files.
# The table is shared with crates/wolf-packer/src/sanitize.rs, so the two rules agree.
#
#   python3 -m unittest tools/test_release_files.py        (or `just test-tools`)
import argparse
import contextlib
import io
import pathlib
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import docker_pack  # noqa: E402
import package_apk  # noqa: E402
import package_desktop  # noqa: E402
import package_game  # noqa: E402
import release_files  # noqa: E402
import zip_game  # noqa: E402

TABLE = HERE.parent / "crates" / "wolf-packer" / "testdata" / "release_files.txt"


def rows():
    for line in TABLE.read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            kind, path = line.split(" ", 1)
            yield kind, path


def write(root, kind, path):
    target = root / path
    target.parent.mkdir(parents=True, exist_ok=True)
    content = b"x"
    if kind == "private" and target.name == "settings.ini":
        content = b"# EasyWolf Player Settings\npad_layout=0\n"
    elif kind == "private" and target.suffix.lower() == ".pem":
        content = b"-----BEGIN PRIVATE\x20KEY-----\nAA\n"
    target.write_bytes(content)
    return target


class Folder(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = pathlib.Path(temp.name) / "Game"
        self.paths = {path: (kind, write(self.root, kind, path)) for kind, path in rows()}
        self.data = self.root / "Data"

    def of(self, kind, inside="Data/"):
        return sorted(p for p, (k, _) in self.paths.items() if k == kind and p.startswith(inside))


class RuleTest(Folder):
    def test_every_name_of_the_table_is_judged_as_wolf_packer_judges_it(self):
        for path, (kind, source) in self.paths.items():
            with self.subTest(path=path):
                if release_files.is_private_file(path, source):
                    found = "private"
                elif release_files.is_save_file(source.name):
                    found = "save"
                else:
                    found = "kept"
                self.assertEqual(found, kind)

    def test_the_line_names_every_save_of_the_game_folder(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            release_files.report(self.data, include_saves=False)
        saves = ", ".join(sorted(self.of("save") + self.of("save", "Save/")))
        self.assertEqual(out.getvalue(), f"Left out the save files (--include-saves packs them): {saves}\n")

    def test_asked_for_only_the_saves_outside_data_are_named(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            release_files.report(self.data, include_saves=True)
        self.assertEqual(out.getvalue(), "Android and Web builds take only the save files inside Data, "
                                         "not: Save/SaveData03.sav\n")

    def test_the_web_stage_holds_no_save_and_nothing_private(self):
        stage = self.root.parent / "stage"
        for include, kinds in ((False, ["kept"]), (True, ["kept", "save"])):
            with contextlib.redirect_stdout(io.StringIO()):
                release_files.stage_data(self.data, stage, include)
            found = sorted("Data/" + p.relative_to(stage).as_posix() for p in stage.rglob("*") if p.is_file())
            self.assertEqual(found, sorted(sum((self.of(kind) for kind in kinds), [])))

    def test_a_folder_with_nothing_to_leave_out_needs_no_stage(self):
        clean = self.root.parent / "Clean" / "Data"
        write(clean, "kept", "Game.dat")
        stage = self.root.parent / "stage"
        write(stage, "kept", "of-an-earlier-build")
        release_files.stage_data(clean, stage, False)
        self.assertFalse(stage.exists())

    def test_the_environment_asks_for_saves_like_wolf_desktop(self):
        for value, asked in (("1", True), ("TRUE", True), ("on", True), ("yes", True),
                             ("0", False), ("off", False), ("", False)):
            self.assertEqual(release_files.asked({"EASYWOLF_PACK_INCLUDE_SAVES": value}), asked, value)
        self.assertFalse(release_files.asked({}))


def quietly(call, *args, **kwargs):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        result = call(*args, **kwargs)
    return result, out.getvalue()


def files(folder, prefix=""):
    return {prefix + p.relative_to(folder).as_posix() for p in folder.rglob("*") if p.is_file()}


class PackagersTest(Folder):
    """Every Python packager and the Docker image, on a game its maker has played."""

    def never(self, found):
        leaked = [p for p, (kind, _) in self.paths.items() if kind == "private" and p in found]
        self.assertEqual(leaked, [])

    def check(self, found, include_saves, inside="Data/"):
        self.never(found)
        saves = self.of("save", inside)
        self.assertEqual(sorted(p for p in saves if p in found), saves if include_saves else [])
        self.assertIn("Data/Save/face.png", found)

    def test_desktop_folders(self):
        exe = self.root.parent / "engine"
        exe.write_bytes(b"engine")
        for include in (False, True):
            release = self.root / "dist" / "Game"
            _, printed = quietly(package_desktop.assemble_linux, self.root, self.data, release, exe,
                                 "Game", b"png", include_saves=include)
            self.check(files(release), include)
            self.assertEqual("Save/SaveData03.sav" in files(release), include)
            self.assertEqual("Left out the save files" in printed, not include)

    def test_android_apk_assets(self):
        for include in (False, True):
            found = {"Data/" + p.as_posix() for p in package_apk.walk_assets(self.data, include)}
            self.check(found, include)

    def test_web_zip_and_its_update_when_saves_are_no_longer_asked_for(self):
        out = self.root.parent / "game.zip"
        for include in (True, False):
            _, printed = quietly(zip_game.pack, self.data, str(out), include)
            with zipfile.ZipFile(out) as archive:
                self.check(set(archive.namelist()), include)
        self.assertIn("Left out the save files", printed)

    def test_the_game_folder_with_wolf_desktop(self):
        engine = self.root.parent / "wolf-desktop"
        engine.write_bytes(b"engine")
        for include, link in ((False, False), (True, False), (False, True)):
            args = argparse.Namespace(data=str(self.data), target=None, out_dir=str(self.root.parent / "out"),
                                      link=link, soundfont=None, max_ticks=1, no_smoke=True,
                                      include_saves=include)
            with mock.patch.object(package_game, "build_release_binary", return_value=engine):
                try:
                    quietly(package_game.package, args)
                except OSError as error:  # Windows without the right to make symbolic links
                    self.skipTest(str(error))
            packaged = self.root.parent / "out" / "Game"
            found = {"Data/" + p for p in files(packaged / "Data")}
            self.check(found, include)

    def test_the_image_and_prebuilt_runs_pass_the_request_on(self):
        out = self.root / "dist"
        for target in docker_pack.TARGETS:
            for include in (False, True):
                plan = docker_pack.plan(target, self.root, out, env={}, include_saves=include)
                self.assertEqual("--include-saves" in plan.commands[0], include, target)
        command = package_apk.pack_command("wolf-desktop", self.root, "linux", out, include_saves=True)
        self.assertIn("--include-saves", command)


if __name__ == "__main__":
    unittest.main()
