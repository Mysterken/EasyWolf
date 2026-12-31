#!/usr/bin/env python3
"""
tools/test_docker_pack.py

Tests for tools/docker_pack.py, the packager image's entry point: what each target runs, what it
refuses, and where the output goes. Nothing is built; the commands are only planned.
"""

import json
import pathlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import docker_pack as dp  # noqa: E402


class GameFolder:
    """A throwaway game folder: Data/ with a .dat inside."""

    def __init__(self, layout="data-folder"):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        if layout == "data-folder":
            (self.root / "Data" / "BasicData").mkdir(parents=True)
            (self.root / "Data" / "BasicData" / "Game.dat").write_bytes(b"x")
        elif layout == "is-data":
            (self.root / "BasicData").mkdir()
            (self.root / "BasicData" / "Game.dat").write_bytes(b"x")
        elif layout == "wolf":
            (self.root / "Data.wolf").write_bytes(b"x")

    def __enter__(self):
        return self.root

    def __exit__(self, *exc):
        self.tmp.cleanup()


class GameDataTest(unittest.TestCase):
    def test_the_data_folder_of_a_game_folder(self):
        with GameFolder("data-folder") as game:
            self.assertEqual(dp.game_data(game), game / "Data")

    def test_a_mounted_data_folder_is_its_own_data(self):
        with GameFolder("is-data") as game:
            self.assertEqual(dp.game_data(game), game)

    def test_a_data_wolf_archive_counts(self):
        with GameFolder("wolf") as game:
            self.assertEqual(dp.game_data(game), game)

    def test_a_missing_or_foreign_folder_is_refused_with_the_mount_hint(self):
        with self.assertRaisesRegex(dp.PackError, r"-v"):
            dp.game_data(Path("/no/such/game"))
        with GameFolder("empty") as game:
            with self.assertRaisesRegex(dp.PackError, "WOLF RPG"):
                dp.game_data(game)


class PlanTest(unittest.TestCase):
    def test_web_builds_the_client_and_copies_the_dereferenced_dist(self):
        with GameFolder() as game:
            out = game / "dist"
            plan = dp.plan("web", game, out)
            (command,) = plan.commands
            self.assertEqual(command[0], "sh")
            self.assertTrue(pathlib.PurePath(command[1]).as_posix().endswith("crates/wolf-web/build.sh"))
            self.assertEqual(command[2], str(game / "Data"))
            self.assertEqual(plan.copy_to, out / "web")
            self.assertEqual(plan.copy_from.name, "dist")
            self.assertEqual(plan.result, out / "web")

    def test_linux_runs_the_desktop_packager_for_linux(self):
        with GameFolder() as game:
            plan = dp.plan("linux", game, game / "dist")
            (command,) = plan.commands
            self.assertTrue(pathlib.PurePath(command[1]).as_posix().endswith("tools/package_desktop.py"))
            self.assertEqual(command[command.index("--platform") + 1], "linux")
            self.assertEqual(command[command.index("--out-dir") + 1], str(game / "dist" / "linux"))
            self.assertEqual(command[command.index("--game") + 1], str(game))

    def test_windows_and_macos_are_refused_with_the_reason(self):
        with GameFolder() as game:
            for target in ("windows", "macos"):
                with self.subTest(target=target):
                    with self.assertRaisesRegex(dp.PackError, target):
                        dp.plan(target, game, game / "dist")


def option(command, name):
    return command[command.index(name) + 1]


class AndroidPlanTest(unittest.TestCase):
    def plan(self, game, **given):
        given.setdefault("env", {})
        return dp.plan("android", game, game / "dist", **given)

    def test_the_released_app_of_the_images_own_version_is_repacked(self):
        with GameFolder() as game:
            plan = self.plan(game)
            (command,) = plan.commands
            self.assertEqual(command[:3], ("wolf-desktop", "--pack", str(game)))
            self.assertEqual(option(command, "--targets"), "android")
            self.assertEqual(option(command, "--release-tag"), f"v{dp.image_version()}")
            self.assertNotIn("--soundfont", command)
            self.assertFalse([note for note in plan.notes if "release" in note])

    def test_the_version_is_the_workspaces(self):
        metadata = subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=dp.ROOT,
                                  check=True, stdout=subprocess.PIPE).stdout
        versions = {p["name"]: p["version"] for p in json.loads(metadata)["packages"]}
        self.assertEqual(dp.image_version(), versions["wolf-desktop"])

    def test_another_release_is_said(self):
        with GameFolder() as game:
            for given in ({"release_tag": "v0.0.1"}, {"env": {"EASYWOLF_RELEASE_TAG": "v0.0.1"}}):
                with self.subTest(given=given):
                    plan = self.plan(game, **given)
                    self.assertEqual(option(plan.commands[0], "--release-tag"), "v0.0.1")
                    self.assertTrue(any("v0.0.1, not" in note for note in plan.notes), plan.notes)

    def test_a_template_folder_downloads_nothing_and_is_said_to_be_unchecked(self):
        with GameFolder() as game:
            plan = self.plan(game, template_dir=Path("/templates"))
            self.assertEqual(option(plan.commands[0], "--template-dir"), str(Path("/templates")))
            self.assertNotIn("--release-tag", plan.commands[0])
            self.assertTrue(any("not checked" in note for note in plan.notes), plan.notes)

    def test_the_apk_is_named_after_the_mounted_folder(self):
        with GameFolder() as game:
            plan = self.plan(game)
            self.assertEqual(plan.collect[1], game / "dist" / "android" / f"{game.name}.apk")

    def test_without_a_key_one_is_kept_in_the_games_folder(self):
        with GameFolder() as game:
            plan = self.plan(game)
            self.assertEqual(plan.env, {"XDG_DATA_HOME": str(game / "signing-key")})
            self.assertEqual(plan.key_dir, game / "signing-key")
            self.assertNotIn("--android-key", plan.commands[0])

    def test_a_given_key_and_soundfont_are_passed_on(self):
        with GameFolder() as game:
            for given in ({"android_key": Path("/k.pem")},
                          {"env": {"EASYWOLF_ANDROID_KEY": "/k.pem"}}):
                with self.subTest(given=given):
                    plan = self.plan(game, soundfont=Path("/a.sf2"), **given)
                    self.assertEqual(option(plan.commands[0], "--android-key"), str(Path("/k.pem")))
                    self.assertEqual(option(plan.commands[0], "--soundfont"), str(Path("/a.sf2")))
                    self.assertEqual((plan.env, plan.key_dir), ({}, None))

    def test_a_java_keystore_variable_is_refused_not_ignored(self):
        with GameFolder() as game:
            with self.assertRaisesRegex(dp.PackError, "--android-key"):
                self.plan(game, env={"CARGO_APK_RELEASE_KEYSTORE": "/my.keystore"})

    def test_a_mounted_data_folder_gets_a_game_folder_and_never_holds_the_key(self):
        with GameFolder("is-data") as game:
            with self.assertRaisesRegex(dp.PackError, "signing key"):
                self.plan(game)
            plan = self.plan(game, android_key=Path("/k.pem"))
            link, folder = plan.link
            self.assertEqual((link.name, link.parent.name), ("Data", game.name))
            self.assertEqual(folder, game.resolve())
            self.assertEqual(plan.commands[0][2], str(link.parent))

    def test_a_wolf_archive_folder_is_packed_as_it_is(self):
        with GameFolder("wolf") as game:
            plan = self.plan(game)
            self.assertIsNone(plan.link)
            self.assertEqual(plan.commands[0][2], str(game))


class CollectTest(unittest.TestCase):
    def test_the_one_apk_takes_the_expected_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp) / ".building"
            work.mkdir()
            (work / "A Title.apk").write_bytes(b"apk")
            dp.collect(work, Path(tmp) / "game.apk")
            self.assertEqual((Path(tmp) / "game.apk").read_bytes(), b"apk")
            self.assertFalse(work.exists())


class CommandLineTest(unittest.TestCase):
    def test_the_output_is_relative_to_the_game_and_defaults_to_dist(self):
        args = dp.parse_args(["--target", "web", "--output", "dist/"])
        self.assertEqual(args.game, dp.DEFAULT_GAME)
        self.assertEqual(args.output, Path("dist"))
        self.assertEqual(dp.parse_args(["--target", "linux"]).output, dp.DEFAULT_OUTPUT)

    def test_main_reports_a_refusal_with_exit_code_2(self):
        with GameFolder() as game:
            self.assertEqual(dp.main(["--target", "windows", "--game", str(game)]), 2)
            self.assertEqual(dp.main(["--target", "web", "--game", "/no/such/game"]), 2)

    def test_the_target_is_required(self):
        with self.assertRaises(SystemExit):
            dp.parse_args([])


if __name__ == "__main__":
    unittest.main()
