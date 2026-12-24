#!/usr/bin/env python3
# Tests of the identity the APK packager gives an app (tools/package_apk.py): the title as an
# Android string, the title fallback chain, the package id, the screen orientation, the icon choice,
# the files the build changes and puts back, the files aapt refuses, and the reading of aapt's answer. Made-up games only; no Android SDK.
#
#   python3 -m unittest tools/test_package_apk.py        (or `just test-tools`)
import contextlib
import io
import pathlib
import re
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import icon_image  # noqa: E402
import package_apk as pkg  # noqa: E402
import pe_icon  # noqa: E402


class EscapingTest(unittest.TestCase):
    def test_a_title_becomes_an_android_string(self):
        for title, expected in [
            ("Plain Title", "Plain Title"),
            ("Bob's Quest", r"Bob\'s Quest"),
            ('The "Best" Game', r"The \"Best\" Game"),
            ("Tom & Jerry", "Tom &amp; Jerry"),
            ("<b>bold</b>", "&lt;b&gt;bold&lt;/b&gt;"),
            ("@home", r"\@home"),
            ("?what", r"\?what"),
            ("mail@home ?", "mail@home ?"),
            (r"back\slash", r"back\\slash"),
            ("日本語のゲーム", "日本語のゲーム"),
            ("ＦＵＬＬ　ＷＩＤＴＨ", "ＦＵＬＬ　ＷＩＤＴＨ"),
            ("", ""),
            ("  \t ", ""),
            ("two\nlines\tand\r\nmore", "two lines and more"),
            ("  padded   spaces  ", "padded spaces"),
        ]:
            self.assertEqual(pkg.android_string(title), expected, repr(title))

    def test_the_resource_is_well_formed_xml(self):
        import xml.etree.ElementTree as ET

        for title in ["Bob's & <Co>", "日本語", "@x"]:
            root = ET.fromstring(pkg.strings_xml(title))
            self.assertEqual(root.find("string").get("name"), "app_name")

    def test_the_committed_resource_is_the_blank_apps(self):
        text = pkg.STRINGS_XML.read_text(encoding="utf-8")
        self.assertEqual(text, pkg.strings_xml(pkg.BLANK_LABEL))


class LabelTest(unittest.TestCase):
    def test_the_fallback_chain(self):
        self.assertEqual(pkg.resolve_label("Some Title", "folder"), ("Some Title", "Game.dat"))
        self.assertEqual(pkg.resolve_label("  Spaced\nTitle ", "folder"), ("Spaced Title", "Game.dat"))
        self.assertEqual(pkg.resolve_label(None, "folder"), ("folder", "folder name"))
        self.assertEqual(pkg.resolve_label("", "folder"), ("folder", "folder name"))
        self.assertEqual(pkg.resolve_label(" \n ", "folder"), ("folder", "folder name"))
        self.assertEqual(pkg.resolve_label(None, ""), ("EasyWolf", "default"))
        self.assertEqual(pkg.resolve_label(None, None), ("EasyWolf", "default"))

    def test_a_game_without_a_readable_title_is_named_for_its_folder(self):
        with tempfile.TemporaryDirectory() as folder:
            game = pathlib.Path(folder) / "Made Up"
            (game / "Data").mkdir(parents=True)
            nothing = lambda path: pe_icon.Found(pe_icon.NONE, detail="no executable")  # noqa: E731
            identity = pkg.game_identity("Made Up", game, game / "Data", lambda data: None, nothing)
            self.assertEqual((identity.label, identity.label_source), ("Made Up", "folder name"))
            identity = pkg.game_identity("Made Up", game, game / "Data", lambda data: "日本語", nothing)
            self.assertEqual((identity.label, identity.label_source), ("日本語", "Game.dat"))


class PackageIdTest(unittest.TestCase):
    def test_the_slug(self):
        for folder, slug in [
            ("My Game", "my_game"),
            ("My  --  Game!!", "my_game"),
            ("3D World", "g3d_world"),
            ("_hidden", "hidden"),
            ("!!!", "game"),
            ("日本語", "game"),
            ("", "game"),
            (None, "game"),
            ("Ünïcode Dëmo", "n_code_d_mo"),
            ("a" * 60, "a" * 24),
            ("x" * 23 + "-tail", "x" * 23),
            ("9" * 60, "g" + "9" * 23),
        ]:
            self.assertEqual(pkg.package_slug(folder), slug, repr(folder))

    def test_the_id(self):
        for folder, label in [
            ("My Game", "My Game"),
            ("3D World", "３Ｄ ワールド"),
            ("!!!", "!!!"),
            ("日本語のゲーム", "日本語のゲーム"),
            ("a" * 80, "A very long title " * 10),
        ]:
            package = pkg.package_id(folder, label)
            self.assertRegex(package, r"^com\.easywolf\.game\.[a-z][a-z0-9_]{0,23}_[0-9a-f]{6}$", package)
            self.assertLessEqual(len(package.rsplit(".", 1)[1]), 24 + 7)

    def test_the_id_is_stable_and_tells_games_apart(self):
        first = pkg.package_id("My Game", "My Game")
        self.assertEqual(first, pkg.package_id("My Game", "My Game"))
        self.assertNotEqual(first, pkg.package_id("My Game", "My Game 2"))
        self.assertNotEqual(first, pkg.package_id("Other", "My Game"))
        # Two games with the same unusable folder name still differ by their titles.
        self.assertNotEqual(pkg.package_id("日本語", "ゲームＡ"), pkg.package_id("日本語", "ゲームＢ"))

    def test_the_hash_is_the_sha256_of_the_label(self):
        # SHA-256("abc") starts with ba7816.
        self.assertTrue(pkg.package_id("x", "abc").endswith("_ba7816"))

    def test_the_title_is_not_in_the_id(self):
        self.assertNotIn("secret", pkg.package_id("folder", "Secret Title"))

    def test_the_package_line_is_set_and_nothing_else(self):
        manifest = (
            '[package]\nname = "wolf-android"\n\n[package.metadata.android]\r\n'
            'package = "com.easywolf.engine"\r\nassets = "assets"\n\n'
            '[package.metadata.android.sdk]\nmin_sdk_version = 26\n'
        )
        changed = pkg.set_package_id(manifest, "com.easywolf.game.x_000000")
        self.assertEqual(
            changed, manifest.replace("com.easywolf.engine", "com.easywolf.game.x_000000")
        )
        self.assertEqual(pkg.set_package_id(changed, "com.easywolf.engine"), manifest)
        with self.assertRaises(ValueError):
            pkg.set_package_id('[package]\nname = "x"\n', "a.b")

    def test_the_committed_manifest_has_the_blank_apps_id(self):
        manifest = pkg.CARGO_TOML.read_bytes().decode("utf-8")
        self.assertEqual(pkg.set_package_id(manifest, pkg.BLANK_PACKAGE), manifest)
        self.assertIn(f'package = "{pkg.BLANK_PACKAGE}"', manifest)


ACTIVITY_SECTION = (
    '[package.metadata.android.application.activity]\r\n'
    'name = "com.easywolf.player.EasyWolfActivity"\r\n'
    'orientation = "userLandscape"\r\n'
    'config_changes = "orientation|screenSize"\n'
)


class OrientationTest(unittest.TestCase):
    def test_the_orientation_line_is_set_and_nothing_else(self):
        manifest = (
            '[package.metadata.android.application]\nlabel = "x"\norientation = "user"\n\n'
            + ACTIVITY_SECTION + '\n[package.metadata.android.sdk]\nmin_sdk_version = 26\n'
        )
        changed = pkg.set_orientation(manifest, "sensorLandscape")
        self.assertEqual(
            changed, manifest.replace('orientation = "userLandscape"', 'orientation = "sensorLandscape"')
        )
        self.assertEqual(pkg.set_orientation(changed, "userLandscape"), manifest)
        with self.assertRaises(ValueError):
            pkg.set_orientation('[package.metadata.android.application.activity]\nname = "x"\n', "user")

    def test_the_committed_manifest_has_the_blank_apps_orientation(self):
        manifest = pkg.CARGO_TOML.read_bytes().decode("utf-8")
        self.assertEqual(pkg.set_orientation(manifest, pkg.BLANK_ORIENTATION), manifest)
        self.assertEqual(pkg.BLANK_ORIENTATION, "userLandscape")
        self.assertEqual(pkg.GAME_ORIENTATION, "sensorLandscape")

    def test_the_engine_app_follows_the_sensor_and_a_game_stays_in_landscape(self):
        self.assertEqual(pkg.blank_identity().orientation, "userLandscape")
        with tempfile.TemporaryDirectory() as folder:
            game = pathlib.Path(folder)
            nothing = lambda path: pe_icon.Found(pe_icon.NONE, detail="no executable")  # noqa: E731
            identity = pkg.game_identity("Made Up", game, game / "Data", lambda data: None, nothing)
        self.assertEqual(identity.orientation, "sensorLandscape")

    def test_only_a_game_rewrites_the_orientation_in_the_manifest(self):
        with tempfile.TemporaryDirectory() as folder:
            crate = pathlib.Path(folder) / "crate"
            crate.mkdir()
            (crate / "Cargo.toml").write_bytes(pkg.CARGO_TOML.read_bytes())
            committed = (crate / "Cargo.toml").read_bytes()
            game = pkg.Identity("T", "x", "com.easywolf.game.t_000000", "generic", "x",
                                orientation=pkg.GAME_ORIENTATION)
            with mock.patch.multiple(pkg, CARGO_TOML=crate / "Cargo.toml", STRINGS_XML=crate / "s.xml",
                                     RES_DIR=crate / "res"):
                with pkg.BuildFiles(crate / "assets", crate) as build:
                    pkg.write_identity(build, pkg.blank_identity())
                    self.assertEqual((crate / "Cargo.toml").read_bytes(), committed)
                    self.assertEqual(build.originals, {})
                    pkg.write_identity(build, game)
                    text = (crate / "Cargo.toml").read_text()
                    self.assertIn('orientation = "sensorLandscape"', text)
                    self.assertNotIn('"userLandscape"', text)
                self.assertEqual((crate / "Cargo.toml").read_bytes(), committed)

    def test_the_orientation_is_read_back_from_the_manifest(self):
        self.assertEqual(pkg.parse_orientation(XMLTREE.format(0xb)), "userLandscape")
        self.assertEqual(pkg.parse_orientation(XMLTREE.format(0x6)), "sensorLandscape")
        self.assertEqual(pkg.parse_orientation(XMLTREE.format(0x63)), "0x63")
        self.assertIsNone(pkg.parse_orientation(XMLTREE.replace("screenOrientation", "other").format(1)))

    def test_the_smoke_check_names_an_orientation_that_is_not_the_apps(self):
        engine = pkg.blank_identity()
        game = pkg.Identity("T", "x", "a.b", "generic", "x", orientation=pkg.GAME_ORIENTATION)
        self.assertEqual(pkg.check_orientation(XMLTREE.format(0xb), engine), [])
        self.assertEqual(pkg.check_orientation(XMLTREE.format(0x6), game), [])
        for text, identity, fragment in [
            (XMLTREE.format(0x6), engine, "sensorLandscape"),
            (XMLTREE.format(0xb), game, "userLandscape"),
            (XMLTREE.replace("screenOrientation", "other").format(1), game, "no screen orientation"),
        ]:
            problems = pkg.check_orientation(text, identity)
            self.assertTrue(any(fragment in problem for problem in problems), (fragment, problems))


class RotationFollowerTest(unittest.TestCase):
    def test_the_activity_acts_on_the_blank_apps_orientation_only(self):
        source = (pkg.JAVA_DIR / "com/easywolf/player/RotationFollower.java").read_text(encoding="utf-8")
        declared = re.search(r"declaredOrientation\(activity\)\s*==\s*ActivityInfo\.SCREEN_ORIENTATION_(\w+)", source)
        self.assertIsNotNone(declared)
        words = pkg.BLANK_ORIENTATION.replace("Landscape", "_LANDSCAPE").upper()
        self.assertEqual(declared.group(1), words)
        self.assertNotEqual(pkg.BLANK_ORIENTATION, pkg.GAME_ORIENTATION)


class TaskBehaviorTest(unittest.TestCase):
    def test_the_committed_manifest_keeps_the_running_task(self):
        manifest = pkg.CARGO_TOML.read_bytes().decode("utf-8")
        self.assertEqual(pkg.check_task_lines(manifest), [])
        # Writing a game's identity changes the orientation and package, not these lines.
        game = pkg.set_orientation(manifest, pkg.GAME_ORIENTATION)
        game = pkg.set_package_id(game, "com.easywolf.game.x_abcdef")
        self.assertEqual(pkg.check_task_lines(game), [])

    def test_a_manifest_without_the_lines_is_named(self):
        for text, fragment in [
            (ACTIVITY_SECTION, "launch_mode"),
            (ACTIVITY_SECTION + 'launch_mode = "standard"\nalways_retain_task_state = true\n', "launch_mode"),
            (ACTIVITY_SECTION + 'launch_mode = "singleTask"\nalways_retain_task_state = false\n', "always_retain"),
            ("[package.metadata.android.application.activity]\nlaunch_mode = \"singleTask\"\n", "always_retain"),
            # Lines of another section do not count.
            (ACTIVITY_SECTION + '[other]\nlaunch_mode = "singleTask"\nalways_retain_task_state = true\n', "launch_mode"),
        ]:
            problems = pkg.check_task_lines(text)
            self.assertTrue(any(fragment in problem for problem in problems), (text, problems))
        good = ACTIVITY_SECTION + 'launch_mode = "singleTask" # keeps it\nalways_retain_task_state = true\n'
        self.assertEqual(pkg.check_task_lines(good), [])

    def test_the_launch_mode_is_read_back_from_the_manifest(self):
        self.assertEqual(pkg.parse_launch_mode(TASK_XMLTREE.format(2, 0xFFFFFFFF)), "singleTask")
        self.assertEqual(pkg.parse_launch_mode(TASK_XMLTREE.format(0, 0)), "standard")
        self.assertEqual(pkg.parse_launch_mode(TASK_XMLTREE.format(0x9, 0)), "0x9")
        self.assertIsNone(pkg.parse_launch_mode(XMLTREE.format(0xA)))
        self.assertIs(pkg.parse_always_retain_task_state(TASK_XMLTREE.format(2, 0xFFFFFFFF)), True)
        self.assertIs(pkg.parse_always_retain_task_state(TASK_XMLTREE.format(2, 0)), False)
        self.assertIsNone(pkg.parse_always_retain_task_state(XMLTREE.format(0xA)))

    def test_the_smoke_check_names_an_activity_that_would_reset_its_task(self):
        self.assertEqual(pkg.check_task_behavior(TASK_XMLTREE.format(2, 0xFFFFFFFF)), [])
        for text, fragment in [
            (TASK_XMLTREE.format(0, 0xFFFFFFFF), "standard"),
            (TASK_XMLTREE.format(2, 0), "alwaysRetainTaskState"),
            (XMLTREE.format(0xA), "standard"),
        ]:
            problems = pkg.check_task_behavior(text)
            self.assertTrue(any(fragment in problem for problem in problems), (fragment, problems))


# `aapt dump xmltree <apk> AndroidManifest.xml`, cut down to the activity.
XMLTREE = """\
N: android=http://schemas.android.com/apk/res/android
  E: manifest (line=2)
    A: package="a.b.c" (Raw: "a.b.c")
    E: application (line=3)
      E: activity (line=4)
        A: android:name(0x01010003)="com.easywolf.player.EasyWolfActivity" (Raw: "com.easywolf.player.EasyWolfActivity")
        A: android:screenOrientation(0x0101001e)=(type 0x10)0x{:x}
        A: android:exported(0x01010010)=(type 0x12)0xffffffff
"""

# The same activity with the launch mode and the task flag, as aapt prints them.
TASK_XMLTREE = """\
N: android=http://schemas.android.com/apk/res/android
  E: manifest (line=2)
    E: application (line=3)
      E: activity (line=4)
        A: android:name(0x01010003)="com.easywolf.player.EasyWolfActivity" (Raw: "com.easywolf.player.EasyWolfActivity")
        A: android:launchMode(0x0101001d)=(type 0x10)0x{:x}
        A: android:alwaysRetainTaskState(0x01010203)=(type 0x12)0x{:x}
"""


class IconChoiceTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.game = pathlib.Path(self.dir.name) / "Game Folder"
        (self.game / "Data").mkdir(parents=True)

    def tearDown(self):
        self.dir.cleanup()

    def identity(self, found):
        return pkg.game_identity(
            "Game Folder", self.game, self.game / "Data", lambda data: "T", lambda path: found
        )

    def test_the_executable_is_found_in_any_letter_case(self):
        self.assertIsNone(pkg.find_game_exe(self.game))
        for name in ("game.exe", "GAME.EXE", "Game.Exe", "GamePro.exe", "gamepro.exe"):
            (self.game / name).write_bytes(b"x")
            self.assertEqual(pkg.find_game_exe(self.game).name, name)
            (self.game / name).unlink()
        (self.game / "Other.exe").write_bytes(b"x")
        self.assertIsNone(pkg.find_game_exe(self.game))
        self.assertIsNone(pkg.find_game_exe(None))

    def test_a_custom_icon_makes_the_games_legacy_icons_and_drops_the_adaptive_ones(self):
        image = icon_image.Image(2, 2, bytes([200, 10, 10, 255]) * 4)
        identity = self.identity(pe_icon.Found(pe_icon.CUSTOM, image, "the game's own, 2x2"))
        self.assertEqual(identity.icon_kind, pe_icon.CUSTOM)
        self.assertEqual(len(identity.icon_files), 18)
        self.assertEqual(sum(1 for c in identity.icon_files.values() if c is not None), 5)
        self.assertIn("the game's own", identity.icon_detail)

    def test_the_stock_unreadable_and_missing_icons_are_the_generic_one(self):
        for kind, detail in [
            (pe_icon.STOCK, "the runtime's stock icon"),
            (pe_icon.UNREADABLE, "resources not readable"),
            (pe_icon.NONE, "no executable beside the Data folder"),
        ]:
            identity = self.identity(pe_icon.Found(kind, detail=detail))
            self.assertIsNone(identity.icon_files, kind)
            self.assertIn("generic EasyWolf icon", identity.icon_detail)
            self.assertIn(detail, identity.icon_detail)

    def test_the_blank_app_is_the_committed_one(self):
        identity = pkg.blank_identity()
        self.assertEqual((identity.label, identity.package), ("EasyWolf", "com.easywolf.engine.restricted"))
        self.assertIsNone(identity.icon_files)


class RestoreTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)
        self.res = self.root / "res"
        (self.res / "values").mkdir(parents=True)
        self.strings = self.res / "values" / "strings.xml"
        self.strings.write_bytes(b"<original/>\r\n\xe3\x81\x82")
        self.cargo = self.root / "Cargo.toml"
        self.cargo.write_bytes(b'package = "a"\r\n')
        self.staging = self.root / "assets"

    def tearDown(self):
        self.dir.cleanup()

    def snapshot(self):
        return sorted(
            (path.relative_to(self.root).as_posix(), path.read_bytes() if path.is_file() else None)
            for path in self.root.rglob("*")
        )

    def test_everything_is_put_back_after_a_forced_failure(self):
        before = self.snapshot()
        with self.assertRaises(RuntimeError):
            with pkg.BuildFiles(self.staging, self.root) as build:
                build.write(self.strings, b"<changed/>")
                build.write(self.strings, b"<changed again/>")
                build.write(self.cargo, b'package = "b"\n')
                build.write(self.res / "mipmap-mdpi" / "ic_launcher.png", b"new file")
                build.write(self.res / "mipmap-hdpi" / "deeper" / "new.png", b"another")
                (self.staging / "Data").mkdir(parents=True)
                (self.staging / "Data" / "file").write_bytes(b"staged")
                self.assertNotEqual(self.snapshot(), before)
                raise RuntimeError("the build failed")
        self.assertEqual(self.snapshot(), before)

    def test_everything_is_put_back_after_ctrl_c(self):
        before = self.snapshot()
        with self.assertRaises(KeyboardInterrupt):
            with pkg.BuildFiles(self.staging, self.root) as build:
                build.write(self.cargo, b"changed")
                raise KeyboardInterrupt
        self.assertEqual(self.snapshot(), before)

    def test_everything_is_put_back_after_a_normal_run(self):
        before = self.snapshot()
        with pkg.BuildFiles(self.staging, self.root) as build:
            build.write(self.strings, b"x")
            self.assertEqual(self.strings.read_bytes(), b"x")
        self.assertEqual(self.snapshot(), before)

    def test_a_file_written_as_none_is_removed_for_the_build_and_restored(self):
        adaptive = self.res / "mipmap-anydpi-v26" / "ic_launcher.xml"
        adaptive.parent.mkdir()
        adaptive.write_bytes(b"<adaptive/>\r\n")
        layer = self.res / "mipmap-mdpi" / "ic_launcher_foreground.png"
        layer.parent.mkdir()
        layer.write_bytes(b"\x89PNG layer")
        kept = self.res / "mipmap-mdpi" / "ic_launcher.png"
        kept.write_bytes(b"legacy")
        absent = self.res / "mipmap-hdpi" / "ic_launcher_monochrome.png"
        before = self.snapshot()
        for error in (None, RuntimeError, KeyboardInterrupt):
            with self.subTest(error=error):
                try:
                    with pkg.BuildFiles(self.staging, self.root) as build:
                        build.write(adaptive, None)
                        build.write(layer, None)
                        build.write(absent, None)  # nothing to remove, nothing to restore
                        build.write(kept, b"transparent")
                        self.assertFalse(adaptive.exists())
                        self.assertFalse(layer.exists())
                        self.assertFalse(absent.exists())
                        # The folder that was left empty goes too; the one with a file stays.
                        self.assertFalse(adaptive.parent.exists())
                        self.assertTrue(layer.parent.is_dir())
                        self.assertEqual(kept.read_bytes(), b"transparent")
                        if error:
                            raise error("stop")
                except (RuntimeError, KeyboardInterrupt):
                    pass
                self.assertEqual(self.snapshot(), before)
                self.assertEqual(adaptive.read_bytes(), b"<adaptive/>\r\n")

    def test_removing_a_file_never_prunes_the_root_or_above(self):
        lone = self.root / "lone" / "file.bin"
        lone.parent.mkdir()
        lone.write_bytes(b"x")
        with pkg.BuildFiles(self.staging, self.root) as build:
            build.write(lone, None)
            self.assertFalse(lone.parent.exists())
            self.assertTrue(self.root.is_dir())
        self.assertEqual(lone.read_bytes(), b"x")

    def test_a_stale_staging_folder_is_cleared_and_removed(self):
        (self.staging / "Data").mkdir(parents=True)
        with pkg.BuildFiles(self.staging, self.root) as build:
            build.clear_staging()
            self.assertFalse(self.staging.exists())
            self.staging.mkdir()
        self.assertFalse(self.staging.exists())

    def test_the_files_written_for_a_game_are_the_ones_restored(self):
        # The packager writes the manifest, the strings and the icon files of res/, all through
        # the context. Run against copies, so that the repository is never touched.
        crate = self.root / "crate"
        (crate / "res" / "values").mkdir(parents=True)
        (crate / "Cargo.toml").write_bytes(pkg.CARGO_TOML.read_bytes())
        (crate / "res" / "values" / "strings.xml").write_bytes(pkg.STRINGS_XML.read_bytes())
        image = icon_image.Image(2, 2, bytes([1, 2, 3, 255]) * 4)
        identity = pkg.Identity("T", "Game.dat", "com.easywolf.game.t_000000", "custom", "x",
                                pkg.make_android_icon.game_files(image))
        before = self.snapshot()
        with mock.patch.multiple(
            pkg, ANDROID_CRATE_DIR=crate, RES_DIR=crate / "res",
            CARGO_TOML=crate / "Cargo.toml", STRINGS_XML=crate / "res" / "values" / "strings.xml",
        ):
            with self.assertRaises(RuntimeError):
                with pkg.BuildFiles(self.staging, crate) as build:
                    pkg.write_identity(build, identity)
                    touched = {path.relative_to(crate).as_posix() for path in build.originals}
                    self.assertIn("Cargo.toml", touched)
                    self.assertIn("res/values/strings.xml", touched)
                    self.assertTrue(all(n.startswith("res/") or n == "Cargo.toml" for n in touched))
                    self.assertEqual(len(touched), 20)
                    self.assertIn("com.easywolf.game.t_000000", (crate / "Cargo.toml").read_text())
                    self.assertIn(">T<", (crate / "res" / "values" / "strings.xml").read_text())
                    raise RuntimeError("stop")
        self.assertEqual(self.snapshot(), before)


BADGING = """\
package: name='com.easywolf.game.made_up_abc123' versionCode='1' versionName='0.1.0'
sdkVersion:'26'
application-label:'Bob's Game'
application-icon-160:'res/mipmap-anydpi-v26/ic_launcher.xml'
application-icon-480:'res/mipmap-anydpi-v26/ic_launcher.xml'
application: label='Bob's Game' icon='res/mipmap-anydpi-v26/ic_launcher.xml'
uses-permission: name='android.permission.VIBRATE'
uses-permission: name='android.permission.INTERNET'
uses-permission: name='android.permission.POST_NOTIFICATIONS'
uses-permission: name='android.permission.WAKE_LOCK'
launchable-activity: name='com.easywolf.player.EasyWolfActivity'  label='' icon=''
"""


class BadgingTest(unittest.TestCase):
    def test_aapts_answer_is_read(self):
        badging = pkg.parse_badging(BADGING)
        self.assertEqual(badging["package"], "com.easywolf.game.made_up_abc123")
        self.assertEqual(badging["label"], "Bob's Game")
        self.assertEqual(badging["icon"], "res/mipmap-anydpi-v26/ic_launcher.xml")
        self.assertEqual(len(badging["icons"]), 2)
        self.assertTrue(badging["launchable"])
        self.assertEqual(badging["launchable_activity"], "com.easywolf.player.EasyWolfActivity")
        self.assertEqual(badging["permissions"], pkg.PERMISSIONS)

    def test_it_is_checked_against_the_identity(self):
        identity = pkg.Identity("Bob's Game", "Game.dat", "com.easywolf.game.made_up_abc123", "x", "x")
        self.assertEqual(pkg.check_identity(pkg.parse_badging(BADGING), identity), [])
        for broken, fragment in [
            (BADGING.replace("made_up_abc123", "other_000000"), "package"),
            (BADGING.replace("application-label:'Bob's Game'", "application-label:'main'"), "label"),
            (re.sub(r"icon='res[^']*'", "icon=''", BADGING), "icon"),
            (BADGING.replace("launchable-activity", "activity"), "launchable"),
            (BADGING.replace("com.easywolf.player.EasyWolfActivity", "android.app.NativeActivity"),
             "launchable activity"),
            (BADGING + "uses-permission: name='android.permission.MANAGE_EXTERNAL_STORAGE'\n",
             "permissions"),
            (BADGING.replace("uses-permission: name='android.permission.INTERNET'\n", ""),
             "permissions"),
        ]:
            problems = pkg.check_identity(pkg.parse_badging(broken), identity)
            self.assertTrue(any(fragment in problem for problem in problems), (fragment, problems))

    def test_the_label_is_compared_as_the_title_was_written(self):
        identity = pkg.Identity("  Spaced\nTitle ", "Game.dat", "a.b", "x", "x")
        badging = {"package": "a.b", "label": "Spaced Title", "icon": "res/ic_launcher.xml",
                   "icons": [], "launchable": "launchable-activity: x",
                   "launchable_activity": pkg.ACTIVITY_CLASS, "permissions": list(pkg.PERMISSIONS)}
        self.assertEqual(pkg.check_identity(badging, identity), [])


class NonAsciiAssetsTest(unittest.TestCase):
    """A made-up game with a file aapt would refuse (a Japanese name) beside one it takes."""

    JAPANESE = "\u3042\u3044\u3046.png"
    NESTED = pathlib.PurePosixPath("BGM") / "\u66f2.ogg"

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)
        self.data = self.root / "Data"
        for relative, content in {
            "BasicData/Game.dat": b"dat",
            "MapData/[Map 1] a+b.mps": b"mps",
            self.JAPANESE: b"png",
            self.NESTED.as_posix(): b"ogg",
            "Notes/readme.txt": b"ignored by extension",
            "_hidden.dat": b"ignored by name",
            "Misc/\u8aac\u660e.dat": b"data",
        }.items():
            path = self.data / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
        self.staging = self.root / "assets"

    def tearDown(self):
        self.dir.cleanup()

    def stage(self, soundfonts=()):
        with mock.patch.object(pkg, "STAGING_ASSETS_DIR", self.staging):
            return pkg.stage_assets(self.data, list(soundfonts))

    def staged(self):
        return sorted(p.relative_to(self.staging / "Data").as_posix()
                      for p in (self.staging / "Data").rglob("*") if p.is_file())

    def test_the_source_files_are_those_the_filter_lets_through(self):
        self.assertEqual(
            sorted(p.as_posix() for p in pkg.walk_assets(self.data)),
            sorted(["BasicData/Game.dat", "MapData/[Map 1] a+b.mps", self.JAPANESE,
                    self.NESTED.as_posix(), "Misc/\u8aac\u660e.dat"]),
        )

    def test_only_non_ascii_names_are_refused(self):
        accepted = ["a b.dat", "[x] (y) #!&'%+,;=@$~^|{}<>.png", "Dir/\u0041.ogg"]
        refused = ["\u3042.png", "Dir\u3042/a.png", "caf\u00e9.dat"]
        self.assertTrue(all(pkg.aapt_accepts(pathlib.PurePosixPath(n)) for n in accepted))
        self.assertFalse(any(pkg.aapt_accepts(pathlib.PurePosixPath(n)) for n in refused))

    def test_the_record_of_the_games_build_is_staged_with_the_data(self):
        from test_pe_icon import versioned_exe

        self.assertIsNone(pkg.version_record(self.root, self.data))
        (self.root / "Game.exe").write_bytes(versioned_exe(3, 714))
        record = pkg.version_record(self.root, self.data)
        self.assertEqual(record, b"3.714\n")
        with mock.patch.object(pkg, "STAGING_ASSETS_DIR", self.staging):
            pkg.stage_assets(self.data, [], record)
        self.assertEqual((self.staging / "Data" / pkg.EXE_VERSION_RECORD).read_bytes(), b"3.714\n")
        # The record a Data folder holds wins; the .txt filter does not lose it.
        (self.data / pkg.EXE_VERSION_RECORD).write_bytes(b"3.303\n")
        self.assertEqual(pkg.version_record(self.root, self.data), b"3.303\n")

    def test_the_staged_assets_hold_only_the_names_aapt_takes(self):
        left_out = self.stage()
        self.assertEqual(self.staged(), ["BasicData/Game.dat", "MapData/[Map 1] a+b.mps"])
        self.assertEqual(
            sorted(p.as_posix() for p in left_out),
            sorted([self.JAPANESE, self.NESTED.as_posix(), "Misc/\u8aac\u660e.dat"]),
        )

    def test_a_game_with_plain_names_leaves_nothing_out(self):
        for left in (self.data / self.JAPANESE, self.data / self.NESTED, self.data / "Misc" / "\u8aac\u660e.dat"):
            left.unlink()
        self.assertEqual(self.stage(), [])
        self.assertEqual(self.staged(), ["BasicData/Game.dat", "MapData/[Map 1] a+b.mps"])

    def index(self, record=None, soundfonts=()):
        with mock.patch.object(pkg, "STAGING_ASSETS_DIR", self.staging):
            pkg.stage_assets(self.data, list(soundfonts), record)
        return (self.staging / pkg.ASSET_INDEX_FILE).read_bytes().decode("utf-8").split("\n")

    def test_the_asset_index_lists_every_data_path_left_out_ones_included(self):
        self.assertEqual(
            self.index(),
            sorted(["BasicData/Game.dat", "MapData/[Map 1] a+b.mps", self.JAPANESE,
                    self.NESTED.as_posix(), "Misc/\u8aac\u660e.dat"]),
        )
        # At the root of the assets, so that the Data folder holds the game's files alone.
        self.assertNotIn(pkg.ASSET_INDEX_FILE, self.staged())
        self.assertTrue((self.staging / pkg.ASSET_INDEX_FILE).is_file())

    def test_the_asset_index_names_the_record_and_the_soundfont_staged_in_data(self):
        font = self.root / "gm.sf2"
        font.write_bytes(b"sf2")
        lines = self.index(record=b"3.714\n", soundfonts=[font])
        self.assertEqual(lines, sorted(lines))
        self.assertIn(pkg.EXE_VERSION_RECORD, lines)
        self.assertIn("soundfont.sf2", lines)
        for line in lines:
            if line in (pkg.EXE_VERSION_RECORD, "soundfont.sf2"):
                self.assertTrue((self.staging / "Data" / line).is_file(), line)
        plain = self.index()
        self.assertNotIn(pkg.EXE_VERSION_RECORD, plain)
        self.assertNotIn("soundfont.sf2", plain)

    def build(self):
        """The APK the build made from the staged assets, as a zip in memory."""
        apk = io.BytesIO()
        with zipfile.ZipFile(apk, "w") as zf:
            zf.writestr("AndroidManifest.xml", b"manifest")
            zf.writestr("lib/arm64-v8a/libmain.so", b"so")
            zf.writestr("classes.dex", b"dex")
            for name in self.staged():
                zf.writestr("assets/Data/" + name, b"x")
        return apk

    def test_the_injection_adds_the_left_out_files_under_the_same_paths(self):
        left_out = self.stage()
        apk = self.build()
        before = zipfile.ZipFile(apk).namelist()
        self.assertEqual(pkg.inject_assets(apk, self.data, left_out), 3)
        with zipfile.ZipFile(apk) as zf:
            self.assertEqual(zf.namelist()[:len(before)], before)
            added = {info.filename: info for info in zf.infolist()[len(before):]}
            self.assertEqual(
                sorted(added),
                sorted(["assets/Data/" + self.JAPANESE, "assets/Data/BGM/\u66f2.ogg",
                        "assets/Data/Misc/\u8aac\u660e.dat"]),
            )
            self.assertEqual(zf.read("assets/Data/" + self.JAPANESE), b"png")
            self.assertEqual(zf.read("assets/Data/Misc/\u8aac\u660e.dat"), b"data")
            for info in added.values():
                self.assertTrue(info.flag_bits & 0x800, f"{info.filename}: no UTF-8 flag")
            # The compressed formats are stored, the rest deflated.
            self.assertEqual(added["assets/Data/" + self.JAPANESE].compress_type, zipfile.ZIP_STORED)
            self.assertEqual(added["assets/Data/BGM/\u66f2.ogg"].compress_type, zipfile.ZIP_STORED)
            self.assertEqual(added["assets/Data/Misc/\u8aac\u660e.dat"].compress_type, zipfile.ZIP_DEFLATED)

    def test_the_count_matches_once_the_files_are_added(self):
        left_out = self.stage()
        apk = self.build()
        expected = pkg.walk_assets(self.data)
        self.assertNotEqual(pkg.check_data_entries(zipfile.ZipFile(apk).namelist(), expected), [])
        pkg.inject_assets(apk, self.data, left_out)
        self.assertEqual(pkg.check_data_entries(zipfile.ZipFile(apk).namelist(), expected), [])

    def test_the_count_check_fails_when_an_entry_is_missing(self):
        left_out = self.stage()
        apk = self.build()
        pkg.inject_assets(apk, self.data, left_out[:-1])
        wrong = pkg.check_data_entries(zipfile.ZipFile(apk).namelist(), pkg.walk_assets(self.data))
        self.assertEqual(len(wrong), 2, wrong)
        self.assertIn("asset count mismatch in APK: 4 vs expected 5", wrong[0])
        self.assertIn("missing in APK: " + left_out[-1].as_posix(), wrong[1])
        # The smoke check stops on it.
        with contextlib.redirect_stderr(io.StringIO()) as stderr, self.assertRaises(SystemExit):
            pkg.smoke_check(apk, pkg.walk_assets(self.data), [])
        self.assertIn("asset count mismatch", stderr.getvalue())

    def test_the_smoke_check_passes_with_every_entry_and_counts_the_soundfont(self):
        font = self.root / "font.sf2"
        font.write_bytes(b"sf2")
        left_out = self.stage([font])
        apk = self.build()
        with zipfile.ZipFile(apk, "a") as zf:
            zf.writestr("assets/soundfont.sf2", b"sf2")
        pkg.inject_assets(apk, self.data, left_out)
        expected = {p.as_posix() for p in pkg.walk_assets(self.data)} | {"soundfont.sf2"}
        with contextlib.redirect_stdout(io.StringIO()):
            pkg.smoke_check(apk, expected, [font])


class BlankSoundFontTest(unittest.TestCase):
    """The blank app carries the web client's soundfont, microGM, so that the games added to it
    have music; it stays a small download."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)

    def tearDown(self):
        self.dir.cleanup()

    def apk(self, names):
        path = self.root / "blank.apk"
        with zipfile.ZipFile(path, "w") as zf:
            for name in names:
                zf.writestr(name, b"x")
        return path

    BASE = ["lib/arm64-v8a/libmain.so", "AndroidManifest.xml", "classes.dex"]

    def test_the_soundfont_is_the_one_tracked_beside_the_web_client(self):
        self.assertEqual(
            pkg.BLANK_SOUNDFONT, pkg.ROOT / "crates" / "wolf-web" / "assets" / "soundfont.sf2")
        self.assertTrue(pkg.BLANK_SOUNDFONT.is_file())
        self.assertFalse(pkg.BLANK_SOUNDFONT.is_symlink(), "a tracked file, not a link")
        self.assertLess(pkg.BLANK_SOUNDFONT.stat().st_size, 8_000_000)

    def test_the_blank_app_stages_the_soundfont_and_no_game(self):
        staging = self.root / "assets"
        with mock.patch.object(pkg, "STAGING_ASSETS_DIR", staging):
            pkg.stage_blank_assets()
        self.assertEqual(sorted(p.name for p in staging.iterdir()), ["soundfont.sf2"])
        self.assertEqual((staging / "soundfont.sf2").read_bytes(), pkg.BLANK_SOUNDFONT.read_bytes())

    def test_staging_the_blank_app_clears_what_an_earlier_run_left(self):
        staging = self.root / "assets"
        (staging / "Data").mkdir(parents=True)
        (staging / "Data" / "old.dat").write_bytes(b"old")
        with mock.patch.object(pkg, "STAGING_ASSETS_DIR", staging):
            pkg.stage_blank_assets()
        self.assertEqual(sorted(p.name for p in staging.iterdir()), ["soundfont.sf2"])

    def test_a_blank_apk_with_the_soundfont_passes_the_smoke_check(self):
        apk = self.apk(self.BASE + ["assets/soundfont.sf2"])
        with contextlib.redirect_stdout(io.StringIO()):
            pkg.smoke_check(apk, set(), [], blank=True)

    def test_a_blank_apk_without_the_soundfont_fails_the_smoke_check(self):
        apk = self.apk(self.BASE)
        with contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
            pkg.smoke_check(apk, set(), [], blank=True)
        self.assertIn("assets/soundfont.sf2", err.getvalue())

    def test_a_blank_apk_that_grew_too_big_fails_the_smoke_check(self):
        apk = self.apk(self.BASE + ["assets/soundfont.sf2"])
        with mock.patch.object(pkg, "BLANK_APK_MAX_BYTES", apk.stat().st_size - 1):
            with contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
                pkg.smoke_check(apk, set(), [], blank=True)
        self.assertIn("too big", err.getvalue())
        with mock.patch.object(pkg, "BLANK_APK_MAX_BYTES", apk.stat().st_size):
            with contextlib.redirect_stdout(io.StringIO()):
                pkg.smoke_check(apk, set(), [], blank=True)

    def test_the_real_limit_leaves_room_for_the_soundfont_and_no_more(self):
        # The engine without a soundfont was 3.6 MB; microGM adds at most its own size.
        self.assertGreater(pkg.BLANK_APK_MAX_BYTES, 3_600_000 + pkg.BLANK_SOUNDFONT.stat().st_size)
        self.assertLessEqual(pkg.BLANK_APK_MAX_BYTES, 16 * 1024 * 1024)


class AlignAndSignTest(unittest.TestCase):
    def test_the_apk_is_aligned_then_signed_with_the_keystore_of_the_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            apk = root / "game.apk"
            apk.write_bytes(b"unsigned")
            keystore = root / "release.keystore"
            keystore.write_bytes(b"ks")
            env = {"CARGO_APK_RELEASE_KEYSTORE": str(keystore),
                   "CARGO_APK_RELEASE_KEYSTORE_PASSWORD": "secret", "PATH": ""}
            calls = []

            def run(command, **_):
                calls.append(command)
                if Path_name(command[0]) == "zipalign":
                    pathlib.Path(command[-1]).write_bytes(b"aligned")
                return mock.Mock(returncode=0, stdout="", stderr="")

            def Path_name(path):
                return pathlib.Path(path).name

            tools = {"zipalign": "/sdk/zipalign", "apksigner": "/sdk/apksigner"}
            with mock.patch.object(pkg.subprocess, "run", run), \
                    mock.patch.object(pkg, "find_build_tool", lambda _env, name: pathlib.Path(tools[name])), \
                    contextlib.redirect_stdout(io.StringIO()):
                pkg.align_and_sign(apk, env, release=True)
            self.assertEqual([Path_name(c[0]) for c in calls], ["zipalign", "apksigner", "apksigner"])
            self.assertEqual(calls[1][1:6], ["sign", "--ks", str(keystore), "--ks-pass", "pass:secret"])
            self.assertEqual(calls[2][1], "verify")
            self.assertEqual(apk.read_bytes(), b"aligned", "the signed copy replaces the APK")
            self.assertEqual(sorted(p.name for p in root.iterdir()), ["game.apk", "release.keystore"])

    def test_a_missing_keystore_stops_the_run(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            pkg.signing_key({"CARGO_APK_RELEASE_KEYSTORE": "/nonexistent/x.keystore"}, release=True)


class StorageFlavourTest(unittest.TestCase):
    """`--storage`: the engine app with All files access, beside the default build."""

    MANAGE = "android.permission.MANAGE_EXTERNAL_STORAGE"
    VIBRATE = "android.permission.VIBRATE"
    BASE_PERMISSIONS = pkg.PERMISSIONS
    BASE = ["lib/arm64-v8a/libmain.so", "classes.dex", "assets/soundfont.sf2"]

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)

    def tearDown(self):
        self.dir.cleanup()

    def manifest_apk(self, manifest):
        path = self.root / "app.apk"
        with zipfile.ZipFile(path, "w") as zf:
            zf.writestr("AndroidManifest.xml", manifest)
            for name in self.BASE:
                zf.writestr(name, b"x")
        return path

    def smoke(self, manifest, storage):
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as err:
            try:
                pkg.smoke_check(self.manifest_apk(manifest), set(), [], blank=True, storage=storage)
            except SystemExit:
                return err.getvalue()
        return None

    def test_the_identity_has_its_own_id_and_name_so_it_installs_beside_the_default_build(self):
        storage, default = pkg.storage_identity(), pkg.blank_identity()
        self.assertEqual(storage.package, "com.easywolf.engine")
        self.assertEqual(default.package, "com.easywolf.engine.restricted")
        self.assertEqual(storage.label, "EasyWolf")
        self.assertEqual(default.label, "EasyWolf")
        self.assertNotEqual(storage.package, default.package)
        self.assertEqual(pkg.STORAGE_APK, "easywolf.apk")
        self.assertEqual(pkg.BLANK_APK, "easywolf-restricted.apk")
        self.assertNotEqual(pkg.STORAGE_APK, pkg.BLANK_APK)
        # The engine app otherwise: its orientation and its icon.
        self.assertEqual(storage.orientation, default.orientation)
        self.assertIsNone(storage.icon_files)

    def test_the_default_identity_has_the_base_permissions_and_no_feature_and_the_storage_one_adds_the_two(self):
        default, storage = pkg.blank_identity(), pkg.storage_identity()
        self.assertEqual(list(default.permissions), self.BASE_PERMISSIONS)
        self.assertEqual(default.features, ())
        self.assertEqual(list(storage.permissions), [*self.BASE_PERMISSIONS, self.MANAGE])
        self.assertEqual(storage.features, ("all-files",))

    def test_the_build_asks_for_the_feature_only_for_the_storage_app(self):
        self.assertEqual(pkg.build_command(True), ["cargo", "apk", "build", "--release", "-p", "wolf-android"])
        self.assertNotIn("--features", pkg.build_command(False))
        storage = pkg.build_command(True, pkg.storage_identity().features)
        self.assertEqual(storage[-2:], ["--features", "all-files"])
        self.assertEqual(storage[:-2], pkg.build_command(True))

    def test_the_permission_entry_goes_after_the_last_one_and_nothing_else_changes(self):
        committed = pkg.CARGO_TOML.read_bytes().decode("utf-8")
        for newline in ("\n", "\r\n"):
            text = committed.replace("\r\n", "\n").replace("\n", newline)
            changed = pkg.add_permission(text, self.MANAGE)
            self.assertEqual(re.findall(r'name = "(android\.permission\.[A-Z_]+)"', changed),
                             [*self.BASE_PERMISSIONS, self.MANAGE])
            added = (f"{newline}[[package.metadata.android.uses_permission]]{newline}"
                     f'name = "{self.MANAGE}"{newline}')
            self.assertEqual(changed.replace(added, "", 1), text)
            # Line endings stay the file's own: the entry's three lines end like the rest.
            self.assertEqual(changed.count("\r\n"), text.count("\r\n") + (3 if newline == "\r\n" else 0))
            with self.assertRaises(ValueError):
                pkg.add_permission(changed, self.MANAGE)
        with self.assertRaises(ValueError):
            pkg.add_permission('[package]\nname = "x"\n', self.MANAGE)

    def test_the_manifest_gets_the_permission_the_id_and_the_name_and_all_is_put_back(self):
        crate = self.root / "crate"
        (crate / "res" / "values").mkdir(parents=True)
        (crate / "Cargo.toml").write_bytes(pkg.CARGO_TOML.read_bytes())
        (crate / "res" / "values" / "strings.xml").write_bytes(pkg.STRINGS_XML.read_bytes())
        before = {p: p.read_bytes() for p in crate.rglob("*") if p.is_file()}
        with mock.patch.multiple(pkg, CARGO_TOML=crate / "Cargo.toml",
                                 STRINGS_XML=crate / "res" / "values" / "strings.xml",
                                 RES_DIR=crate / "res"):
            with pkg.BuildFiles(crate / "assets", crate) as build:
                pkg.write_identity(build, pkg.storage_identity())
                text = (crate / "Cargo.toml").read_text(encoding="utf-8")
                self.assertIn('package = "com.easywolf.engine"', text)
                self.assertEqual(re.findall(r'name = "(android\.permission\.[A-Z_]+)"', text),
                                 [*self.BASE_PERMISSIONS, self.MANAGE])
                self.assertIn('orientation = "userLandscape"', text)
                # Same name as the restricted build: strings.xml is left as committed.
                self.assertEqual((crate / "res" / "values" / "strings.xml").read_bytes(), pkg.STRINGS_XML.read_bytes())
            self.assertEqual({p: p.read_bytes() for p in crate.rglob("*") if p.is_file()}, before)
            # The default app writes none of it.
            with pkg.BuildFiles(crate / "assets", crate) as build:
                pkg.write_identity(build, pkg.blank_identity())
                self.assertEqual(build.originals, {})
                self.assertNotIn(self.MANAGE, (crate / "Cargo.toml").read_text(encoding="utf-8"))

    def test_the_committed_manifest_is_the_default_builds(self):
        text = pkg.CARGO_TOML.read_text(encoding="utf-8")
        self.assertNotIn(f'name = "{self.MANAGE}"', text)
        self.assertNotIn(f'package = "{pkg.STORAGE_PACKAGE}"', text)
        self.assertIn(f'package = "{pkg.BLANK_PACKAGE}"', text)

    def test_the_flags(self):
        self.assertTrue(pkg.parse_args(["--blank", "--storage"]).storage)
        self.assertTrue(pkg.parse_args(["--storage"]).storage)
        self.assertFalse(pkg.parse_args(["--blank"]).storage)
        self.assertIsNone(pkg.parse_args(["--storage"]).target)

    def test_a_packaged_game_cannot_be_a_storage_build(self):
        data = self.root / "Data"
        data.mkdir()
        for argv in (["--storage", "--data", str(data)], ["--blank", "--storage", "--data", str(data)],
                     ["--storage", "--target", "v3"], ["--blank", "--storage", "--target", "sample"],
                     ["--data", str(data), "--storage"]):
            with self.subTest(argv=argv):
                with mock.patch.object(pkg, "setup_android_env") as env, \
                     mock.patch.object(pkg, "build_apk") as build, \
                     contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit) as stop:
                    pkg.package_apk(pkg.parse_args(argv))
                self.assertEqual(stop.exception.code, 1)
                self.assertIn("cannot be a storage build", err.getvalue())
                self.assertIn("--storage", err.getvalue())
                env.assert_not_called()
                build.assert_not_called()

    def test_a_game_without_storage_still_resolves_its_target(self):
        self.assertEqual(pkg.parse_args(["--target", "v3"]).target, "v3")
        with mock.patch.object(pkg, "TARGETS_DIR", self.root):
            (self.root / "wolf_game_v3691_en" / "Data").mkdir(parents=True)
            name, _, data = pkg.resolve_game(pkg.parse_args([]))
        self.assertEqual(name, "sample")
        self.assertEqual(data, self.root / "wolf_game_v3691_en" / "Data")

    def test_the_manifest_check_expects_the_permission_list_of_the_mode_both_ways(self):
        both = pkg.parse_badging(BADGING + f"uses-permission: name='{self.MANAGE}'\n")
        base_only = pkg.parse_badging(BADGING)
        default = pkg.Identity("Bob's Game", "x", "com.easywolf.game.made_up_abc123", "x", "x")
        storage = pkg.Identity("Bob's Game", "x", "com.easywolf.game.made_up_abc123", "x", "x",
                            permissions=pkg.storage_identity().permissions)

        def has_permission_problem(badging, identity):
            return any("permissions" in problem for problem in pkg.check_identity(badging, identity))

        self.assertFalse(has_permission_problem(base_only, default))
        self.assertFalse(has_permission_problem(both, storage))
        self.assertTrue(has_permission_problem(both, default), "a default build with the extra permission")
        self.assertTrue(has_permission_problem(base_only, storage), "a storage build without it")
        other = pkg.parse_badging(BADGING + "uses-permission: name='android.permission.CAMERA'\n")
        self.assertTrue(has_permission_problem(other, default))
        self.assertTrue(has_permission_problem(other, storage))

    def test_the_compiled_manifest_is_checked_without_aapt_in_either_encoding(self):
        name = self.MANAGE
        for manifest in (b"binary " + name.encode("utf-8") + b" xml", name.encode("utf-16-le")):
            self.assertTrue(pkg.declares_permission(manifest, name))
            self.assertIn("default build declares", self.smoke(manifest, storage=False))
            self.assertIsNone(self.smoke(manifest, storage=True))
        plain = b"binary " + self.VIBRATE.encode("utf-8")
        self.assertFalse(pkg.declares_permission(plain, name))
        self.assertIsNone(self.smoke(plain, storage=False))
        self.assertIn("storage build does not declare", self.smoke(plain, storage=True))


def missing_android_tools():
    """What the real Java build lacks on this machine, each with how to provide it."""
    env = pkg.setup_android_env()
    found = (
        (pkg.find_java_tool(env, "javac"), "no javac (install a JDK or set JAVA_HOME)"),
        (pkg.find_build_tool(env, "d8"), "no d8 (set ANDROID_HOME to an Android SDK with build-tools)"),
        (pkg.find_android_jar(env), "no android.jar (set ANDROID_HOME to an Android SDK with a platform)"),
    )
    return [why for tool, why in found if tool is None]


class JavaDexTest(unittest.TestCase):
    """The Java activity: how it is compiled into classes.dex, and what is checked of the result."""

    JAR = pathlib.Path("/sdk/platforms/android-34/android.jar")

    def test_javac_targets_java_8_without_debug_info_against_the_android_jar(self):
        command = pkg.javac_command("/jdk/javac", self.JAR, pathlib.Path("/out"), [pathlib.Path("A.java")])
        self.assertEqual(command, ["/jdk/javac", "--release", "8", "-g:none", "-Xlint:-options",
                                   "-cp", str(self.JAR), "-d", str(pathlib.Path("/out")), "A.java"])

    def test_d8_makes_a_release_dex_with_the_android_jar_as_library(self):
        command = pkg.d8_command("/sdk/d8", self.JAR, pathlib.Path("/out"),
                                 [pathlib.Path("/out/a/B.class"), pathlib.Path("/out/a/C.class")])
        self.assertEqual(command, ["/sdk/d8", "--release", "--lib", str(self.JAR), "--output",
                                   str(pathlib.Path("/out")), str(pathlib.Path("/out/a/B.class")),
                                   str(pathlib.Path("/out/a/C.class"))])

    def test_a_class_with_a_dollar_in_its_name_is_refused(self):
        pkg.check_class_names(["a/B.class", "a/C.class"])
        for name in ("a/B$1.class", "a/B$Inner.class"):
            with contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
                pkg.check_class_names(["a/B.class", name])
            self.assertIn(name, err.getvalue())
            self.assertIn("d8", err.getvalue())

    def test_the_android_jar_is_the_target_sdks_else_the_newest(self):
        with tempfile.TemporaryDirectory() as tmp:
            sdk = pathlib.Path(tmp)
            for level in ("android-30", "android-35", "android-9"):
                (sdk / "platforms" / level).mkdir(parents=True)
                (sdk / "platforms" / level / "android.jar").write_bytes(b"jar")
            (sdk / "platforms" / "android-34").mkdir()  # no jar inside
            env = {"ANDROID_HOME": tmp}
            self.assertEqual(pkg.find_android_jar(env, 30), sdk / "platforms/android-30/android.jar")
            self.assertEqual(pkg.find_android_jar(env, 34), sdk / "platforms/android-35/android.jar")
            self.assertIsNone(pkg.find_android_jar({}, 34))

    def test_the_sdk_tools_are_found_under_their_windows_names_too(self):
        with tempfile.TemporaryDirectory() as tmp:
            for version, name in (("33.0.0", "d8.bat"), ("34.0.0", "d8.bat"), ("34.0.0", "aapt.exe")):
                folder = pathlib.Path(tmp) / "build-tools" / version
                folder.mkdir(parents=True, exist_ok=True)
                (folder / name).write_bytes(b"")
            env = {"ANDROID_HOME": tmp, "PATH": ""}
            tools = pathlib.Path(tmp) / "build-tools" / "34.0.0"
            self.assertEqual(pkg.find_build_tool(env, "d8"), tools / "d8.bat")
            self.assertEqual(pkg.find_build_tool(env, "aapt"), tools / "aapt.exe")

    def test_cargo_joins_the_path_with_the_systems_separator(self):
        with mock.patch.dict(pkg.os.environ, {"PATH": "first"}):
            path = pkg.setup_android_env()["PATH"]
        self.assertEqual(path.split(pkg.os.pathsep)[-1], "first")

    def test_a_missing_compiler_stops_the_run_with_a_message(self):
        with tempfile.TemporaryDirectory() as tmp:
            for tools in ({"javac": None, "d8": "/sdk/d8"}, {"javac": "/jdk/javac", "d8": None}):
                with mock.patch.object(pkg, "find_java_tool", lambda _env, name, t=tools: t[name]), \
                        mock.patch.object(pkg, "find_build_tool", lambda _env, name, t=tools: t.get(name)), \
                        mock.patch.object(pkg, "find_android_jar", lambda *_: self.JAR), \
                        contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
                    pkg.compile_java({}, pathlib.Path(tmp))
                missing = "javac" if tools["javac"] is None else "d8"
                self.assertIn(missing, err.getvalue())
                self.assertIn("not found", err.getvalue())

    def test_the_dex_is_added_to_the_apk_and_nothing_else_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            apk = root / "a.apk"
            with zipfile.ZipFile(apk, "w") as zf:
                zf.writestr("AndroidManifest.xml", b"manifest")
            dex = root / "classes.dex"
            dex.write_bytes(b"dex\n035")
            pkg.inject_dex(apk, dex)
            with zipfile.ZipFile(apk) as zf:
                self.assertEqual(sorted(zf.namelist()), ["AndroidManifest.xml", "classes.dex"])
                self.assertEqual(zf.read("classes.dex"), b"dex\n035")
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                pkg.inject_dex(apk, dex)  # there is one already

    def test_the_smoke_check_wants_the_dex(self):
        with tempfile.TemporaryDirectory() as tmp:
            apk = pathlib.Path(tmp) / "blank.apk"
            entries = ["lib/arm64-v8a/libmain.so", "AndroidManifest.xml"]

            def build(names):
                with zipfile.ZipFile(apk, "w") as zf:
                    for name in names:
                        zf.writestr(name, b"x")

            build(entries + ["classes.dex", "assets/soundfont.sf2"])
            with contextlib.redirect_stdout(io.StringIO()):
                pkg.smoke_check(apk, set(), [], blank=True)
            build(entries + ["assets/soundfont.sf2"])
            with contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit):
                pkg.smoke_check(apk, set(), [], blank=True)
            self.assertIn("classes.dex", err.getvalue())

    def test_the_committed_manifest_names_the_activity_and_asks_for_the_base_permissions(self):
        text = pkg.CARGO_TOML.read_text(encoding="utf-8")
        self.assertIn(f'name = "{pkg.ACTIVITY_CLASS}"', text)
        self.assertIn("has_code = true", text)
        self.assertEqual(re.findall(r'name = "(android\.permission\.[A-Z_]+)"', text),
                         pkg.PERMISSIONS)

    @unittest.skipIf(missing_android_tools(), ", ".join(missing_android_tools()))
    def test_the_real_sources_compile_to_a_dex_with_top_level_classes_only(self):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            dex = pkg.compile_java(pkg.setup_android_env(), pathlib.Path(tmp))
            self.assertEqual(dex.name, "classes.dex")
            self.assertEqual(dex.read_bytes()[:4], b"dex\n")
            classes = sorted(p.name for p in pathlib.Path(tmp).rglob("*.class"))
            # One class for each source file, named after it: no other class, none missing.
            expected = sorted(f"{source.stem}.class" for source in pkg.JAVA_DIR.rglob("*.java"))
            self.assertIn("EasyWolfActivity.class", expected)
            self.assertEqual(classes, expected)


class PrebuiltTest(unittest.TestCase):
    """--prebuilt / --template: wolf-desktop repacks; no cargo-apk, aapt, zipalign or apksigner."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name).resolve()
        self.addCleanup(self.dir.cleanup)
        data = self.root / "My Game" / "Data"
        data.mkdir(parents=True)
        self.data = data
        self.out = self.root / "out"
        self.wd = self.root / "wolf-desktop"
        self.wd.write_bytes(b"#!wd")
        self.apk = self.root / "easywolf-android.apk"
        with zipfile.ZipFile(self.apk, "w") as archive:
            archive.writestr("AndroidManifest.xml", b"axml")
        for name in ("setup_android_env", "build_apk", "align_and_sign", "compile_java", "inject_dex"):
            patch = mock.patch.object(pkg, name, side_effect=AssertionError(name))
            patch.start()
            self.addCleanup(patch.stop)
        patch = mock.patch.object(pkg.subprocess, "run", side_effect=AssertionError("subprocess"))
        patch.start()
        self.addCleanup(patch.stop)

    def args(self, *extra):
        return pkg.parse_args(["--data", str(self.data), "--out-dir", str(self.out), *extra])

    def packed(self, *extra, returncode=0):
        run = mock.Mock(return_value=mock.Mock(returncode=returncode))
        with contextlib.redirect_stdout(io.StringIO()):
            pkg.package_prebuilt_apk(self.args("--wolf-desktop", str(self.wd), *extra), run=run)
        return run

    def test_the_flags_are_parsed(self):
        args = self.args()
        self.assertFalse(args.prebuilt)
        self.assertIsNone(args.template)
        args = self.args("--prebuilt", "--template", str(self.apk), "--wolf-desktop", str(self.wd))
        self.assertTrue(args.prebuilt)
        self.assertEqual(args.template, self.apk)
        self.assertEqual(args.wolf_desktop, self.wd)

    def test_package_apk_takes_the_prebuilt_path_without_building(self):
        with mock.patch.object(pkg, "package_prebuilt_apk") as prebuilt:
            pkg.package_apk(self.args("--prebuilt"))
            prebuilt.assert_called_once()
            pkg.package_apk(self.args("--template", str(self.apk)))  # --template implies it
            self.assertEqual(prebuilt.call_count, 2)

    def test_an_apk_template_is_delegated_to_wolf_desktop(self):
        run = self.packed("--template", str(self.apk))
        command = run.call_args.args[0]
        self.assertEqual(command[:2], [str(self.wd), "--pack"])
        self.assertEqual(command[2], str((self.data.parent)))
        self.assertEqual(command[command.index("--targets") + 1], "android")
        self.assertEqual(command[command.index("--out") + 1], str(self.out))
        self.assertEqual(command[command.index("--template-dir") + 1], str(self.root))
        self.assertTrue(self.out.is_dir())

    def test_a_template_with_another_name_is_staged_under_the_release_name(self):
        other = self.root / "downloads" / "my-template.apk"
        other.parent.mkdir()
        other.write_bytes(self.apk.read_bytes())
        seen = []

        def run(command):
            template_dir = pathlib.Path(command[command.index("--template-dir") + 1])
            seen.append((template_dir / "easywolf-android.apk").is_file())
            return mock.Mock(returncode=0)

        with contextlib.redirect_stdout(io.StringIO()):
            pkg.package_prebuilt_apk(self.args("--wolf-desktop", str(self.wd), "--template", str(other)), run=run)
        self.assertEqual(seen, [True])

    def test_a_template_folder_is_resolved_to_its_apk(self):
        run = self.packed("--template", str(self.root))
        self.assertEqual(run.call_args.args[0][run.call_args.args[0].index("--template-dir") + 1], str(self.root))
        empty = self.root / "empty"
        empty.mkdir()
        with self.assertRaisesRegex(pkg.PrebuiltError, "holds no easywolf-android.apk"):
            self.packed("--template", str(empty))

    def test_without_a_template_wolf_desktop_uses_its_cache(self):
        command = self.packed().call_args.args[0]
        self.assertNotIn("--template-dir", command)

    def test_compress_is_passed_on(self):
        command = self.packed("--compress", "balanced").call_args.args[0]
        self.assertEqual(command[command.index("--compress") + 1], "balanced")

    def test_a_missing_template_is_refused(self):
        with self.assertRaisesRegex(pkg.PrebuiltError, "was not found"):
            self.packed("--template", str(self.root / "nope.apk"))

    def test_a_template_that_is_not_an_apk_is_refused(self):
        junk = self.root / "junk.apk"
        junk.write_bytes(b"not a zip")
        with self.assertRaisesRegex(pkg.PrebuiltError, "not an APK"):
            self.packed("--template", str(junk))
        nomanifest = self.root / "nomanifest.apk"
        with zipfile.ZipFile(nomanifest, "w") as archive:
            archive.writestr("classes.dex", b"x")
        with self.assertRaisesRegex(pkg.PrebuiltError, "no AndroidManifest.xml"):
            self.packed("--template", str(nomanifest))

    def test_no_wolf_desktop_says_what_to_give(self):
        with mock.patch.object(pkg.shutil, "which", return_value=None), \
                mock.patch.object(pkg, "ROOT", self.root):
            with self.assertRaisesRegex(pkg.PrebuiltError, "--wolf-desktop PATH"):
                pkg.package_prebuilt_apk(self.args("--template", str(self.apk)), run=mock.Mock())

    def test_a_missing_wolf_desktop_path_is_refused(self):
        with self.assertRaisesRegex(pkg.PrebuiltError, "not found"):
            pkg.package_prebuilt_apk(self.args("--wolf-desktop", str(self.root / "nope")), run=mock.Mock())

    def test_wolf_desktop_is_found_on_the_path(self):
        with mock.patch.object(pkg.shutil, "which", return_value=str(self.wd)):
            self.assertEqual(pkg.find_wolf_desktop(), self.wd)

    def test_a_failed_pack_is_an_error(self):
        with self.assertRaisesRegex(pkg.PrebuiltError, "failed"):
            self.packed(returncode=3)

    def test_flags_that_make_no_sense_with_a_template_are_refused(self):
        for extra in (["--blank"], ["--storage"], ["--dev"], ["--soundfont", str(self.apk)]):
            with self.assertRaises(pkg.PrebuiltError, msg=extra):
                pkg.package_prebuilt_apk(self.args("--prebuilt", *extra), run=mock.Mock())

    def test_main_path_exits_with_the_message(self):
        args = self.args("--template", str(self.root / "nope.apk"))
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(SystemExit):
            pkg.package_apk(args)
        self.assertIn("was not found", err.getvalue())


if __name__ == "__main__":
    unittest.main()
