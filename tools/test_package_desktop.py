#!/usr/bin/env python3
# Tests of the desktop packager (tools/package_desktop.py) and the pieces it uses to give
# Game.exe its icon: the .ico writer of tools/pe_icon.py and the icon resource step of
# tools/build_windows.py. Executables and games are made here; nothing is cross-built.
#
#   python3 -m unittest tools/test_package_desktop.py        (or `just test-tools`)
import pathlib
import shutil
import struct
import sys
import tempfile
import unittest
import zipfile
from unittest import mock
from xml.etree import ElementTree

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import build_windows  # noqa: E402
import icon_image  # noqa: E402
import package_apk  # noqa: E402
import package_desktop  # noqa: E402
import pe_icon  # noqa: E402
from test_pe_icon import RED, dib32, exe_with_icon, pe_file, pixels_of, versioned_exe  # noqa: E402

RED_2X2 = [[RED, RED], [RED, RED]]


def ico_entries(data):
    """[(width, height, planes, bits, blob)] of the images of an .ico file, widths of 0 as 256."""
    reserved, kind, count = struct.unpack_from("<HHH", data, 0)
    assert (reserved, kind) == (0, 1)
    out = []
    for i in range(count):
        w, h, colors, zero, planes, bits, size, offset = struct.unpack_from("<BBBBHHII", data, 6 + 16 * i)
        assert colors == 0 and zero == 0
        out.append((w or 256, h or 256, planes, bits, data[offset:offset + size]))
    return out


def icon_exe(entries=None):
    return exe_with_icon(entries or [(2, 2, 32, dib32(RED_2X2))])


class IcoTest(unittest.TestCase):
    def test_extract_writes_the_header_directory_and_blocks(self):
        small, big = dib32(RED_2X2), dib32([[RED] * 4] * 4)
        data = pe_icon.extract_ico(icon_exe([(2, 2, 32, small), (4, 4, 32, big)]))
        self.assertEqual(data[:6], struct.pack("<HHH", 0, 1, 2))
        entries = ico_entries(data)
        # The group lists the largest image first.
        self.assertEqual([(w, h, p, b) for w, h, p, b, _ in entries], [(4, 4, 1, 32), (2, 2, 1, 32)])
        self.assertEqual([blob for *_, blob in entries], [big, small])
        # The directory points at the blocks one after the other, right after itself.
        self.assertEqual(struct.unpack_from("<I", data, 6 + 12)[0], 6 + 16 * 2)
        self.assertEqual(len(data), 6 + 16 * 2 + len(small) + len(big))

    def test_the_extracted_icon_decodes_to_the_same_image(self):
        data = pe_icon.extract_ico(icon_exe())
        (_, _, _, _, blob), = ico_entries(data)
        self.assertEqual(pe_icon.decode_entry(blob).rgba, pixels_of(RED_2X2).rgba)

    def test_a_256_pixel_image_is_written_as_zero(self):
        data = pe_icon.build_ico([(256, 256, 32, b"\x89PNG\r\n\x1a\nxx")])
        self.assertEqual(data[6:8], b"\0\0")
        self.assertEqual(ico_entries(data)[0][:2], (256, 256))

    def test_no_icon_group_and_not_a_pe_file_are_refused(self):
        with self.assertRaises(pe_icon.NoIcon):
            pe_icon.extract_ico(pe_file(bytes(64), with_directory=False))
        with self.assertRaises(pe_icon.PeError):
            pe_icon.extract_ico(b"not an executable")

    def test_build_ico_refuses_what_an_ico_cannot_hold(self):
        with self.assertRaises(ValueError):
            pe_icon.build_ico([])
        with self.assertRaises(ValueError):
            pe_icon.build_ico([(300, 300, 32, b"x")])


class SaveIcoTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name).resolve()
        self.out = self.root / "game.ico"

    def tearDown(self):
        self.dir.cleanup()

    def test_a_custom_icon_is_the_games_own(self):
        exe = self.root / "Game.exe"
        exe.write_bytes(icon_exe())
        found = pe_icon.save_ico(exe, self.out)
        self.assertEqual(found.kind, pe_icon.CUSTOM)
        self.assertEqual(self.out.read_bytes(), pe_icon.extract_ico(exe.read_bytes()))

    def test_without_a_game_exe_the_generic_icon_is_written(self):
        found = pe_icon.save_ico(None, self.out)
        self.assertEqual(found.kind, pe_icon.NONE)
        sizes = [(w, h) for w, h, *_ in ico_entries(self.out.read_bytes())]
        self.assertIn((256, 256), sizes)
        self.assertIn((16, 16), sizes)

    def test_an_executable_without_an_icon_or_with_garbage_gets_the_generic_one(self):
        exe = self.root / "Game.exe"
        for content in (pe_file(bytes(64), with_directory=False), b"garbage"):
            exe.write_bytes(content)
            found = pe_icon.save_ico(exe, self.out)
            self.assertNotEqual(found.kind, pe_icon.CUSTOM)
            self.assertEqual(self.out.read_bytes(), package_desktop_generic())

    def test_the_stock_icon_gets_the_generic_one(self):
        stock = mock.Mock(kind=pe_icon.STOCK, detail="the runtime's stock icon")
        with mock.patch.object(pe_icon, "load_icon", return_value=stock):
            found = pe_icon.save_ico(self.root / "Game.exe", self.out)
        self.assertEqual(found.kind, pe_icon.STOCK)
        self.assertEqual(self.out.read_bytes(), package_desktop_generic())

    def test_the_generic_icon_is_the_same_bytes_every_time_and_decodes(self):
        first = package_desktop_generic()
        self.assertEqual(first, package_desktop_generic())
        for w, h, _, bits, blob in ico_entries(first):
            image = icon_image.decode_png(blob)
            self.assertEqual((image.width, image.height, bits), (w, h, 32))


def package_desktop_generic():
    import make_android_icon

    return make_android_icon.generic_ico()


class IconResourceTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name).resolve()
        self.ico = self.root / "game.ico"
        self.ico.write_bytes(pe_icon.extract_ico(icon_exe()))

    def tearDown(self):
        self.dir.cleanup()

    def test_the_resource_script_is_one_icon_line(self):
        self.assertEqual(build_windows.rc_text("game.ico"), '1 ICON "game.ico"\r\n')

    def test_llvm_rc_is_run_on_a_script_beside_the_icon(self):
        calls = []

        def fake_run(command, cwd, **_):
            calls.append((command, pathlib.Path(cwd)))
            self.assertEqual((pathlib.Path(cwd) / "game.rc").read_bytes(), b'1 ICON "game.ico"\r\n')
            self.assertEqual((pathlib.Path(cwd) / "game.ico").read_bytes(), self.ico.read_bytes())
            (pathlib.Path(cwd) / "game.res").write_bytes(b"RES")
            return mock.Mock(returncode=0, stdout="", stderr="")

        with mock.patch.object(build_windows.subprocess, "run", fake_run):
            res = build_windows.compile_icon_resource(self.ico, self.root / "res", "/usr/bin/llvm-rc-18")
        self.assertEqual(calls[0][0], ["/usr/bin/llvm-rc-18", "game.rc", "/fo", "game.res"])
        self.assertEqual(res.read_bytes(), b"RES")
        self.assertEqual(res.parent, self.root / "res")
        self.assertRegex(res.name, r"^game-[0-9a-f]{8}\.res$")

    def test_the_resource_is_named_after_the_icon_and_built_once(self):
        def fake_run(command, cwd, **_):
            (pathlib.Path(cwd) / "game.res").write_bytes(b"RES")
            return mock.Mock(returncode=0, stdout="", stderr="")

        with mock.patch.object(build_windows.subprocess, "run") as run:
            run.side_effect = fake_run
            first = build_windows.compile_icon_resource(self.ico, self.root / "res", "llvm-rc")
            again = build_windows.compile_icon_resource(self.ico, self.root / "res", "llvm-rc")
            self.assertEqual(first, again)
            self.assertEqual(run.call_count, 1)
            self.ico.write_bytes(pe_icon.build_ico([(2, 2, 32, dib32([[(0, 0, 255, 255)] * 2] * 2))]))
            other = build_windows.compile_icon_resource(self.ico, self.root / "res", "llvm-rc")
            self.assertNotEqual(first, other)

    def test_a_failing_llvm_rc_or_a_non_icon_is_a_build_error(self):
        failed = mock.Mock(returncode=1, stdout="", stderr="boom")
        with mock.patch.object(build_windows.subprocess, "run", return_value=failed):
            with self.assertRaisesRegex(build_windows.BuildError, "boom"):
                build_windows.compile_icon_resource(self.ico, self.root / "res", "llvm-rc")
        junk = self.root / "junk.ico"
        junk.write_bytes(b"not an icon")
        with self.assertRaisesRegex(build_windows.BuildError, "not a Windows .ico"):
            build_windows.compile_icon_resource(junk, self.root / "res", "llvm-rc")
        with self.assertRaises(build_windows.BuildError):
            build_windows.compile_icon_resource(self.root / "missing.ico", self.root / "res", "llvm-rc")

    def test_llvm_rc_is_found_with_or_without_a_version_suffix(self):
        bin_dir = self.root / "bin"
        for name in ("llvm-rc-14", "llvm-rc-18", "llvm-rcx"):
            (bin_dir).mkdir(exist_ok=True)
            (bin_dir / name).write_bytes(b"")
        with mock.patch.dict(build_windows.os.environ, {"PATH": str(bin_dir)}):
            self.assertEqual(build_windows.find_llvm_rc().name, "llvm-rc-18")
        with mock.patch.dict(build_windows.os.environ, {"PATH": str(self.root / "none")}), \
                mock.patch.object(build_windows, "newest_tool", return_value=None):
            with self.assertRaisesRegex(build_windows.BuildError, "llvm-rc"):
                build_windows.find_llvm_rc()

    def test_the_resource_goes_to_the_linker_through_cargo_rustc(self):
        args = (False, "target", "lld", "cl", "lib.exe", "LIB", "INC")
        command, env = build_windows.cargo_command(*args, resource="/t/game-1234abcd.res")
        self.assertEqual(command[:2], ["cargo", "rustc"])
        self.assertIn("--release", command)
        self.assertEqual(command[command.index("--"):], ["--", "-Clink-arg=/t/game-1234abcd.res"])
        self.assertNotIn("game-1234abcd", env["RUSTFLAGS"])  # the dependencies are not rebuilt
        plain, _ = build_windows.cargo_command(*args)
        self.assertEqual(plain[:2], ["cargo", "build"])
        self.assertNotIn("-Clink-arg", " ".join(plain))

    def test_icon_with_check_is_refused(self):
        with mock.patch.object(build_windows, "require_target"):
            with self.assertRaisesRegex(build_windows.BuildError, "--check"):
                build_windows.cross_build(self.root, check=True, icon=self.ico)


class GameFolder(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name).resolve()
        self.game = self.root / "src" / "My Game"
        (self.game / "Data" / "BasicData").mkdir(parents=True)
        (self.game / "Data" / "BasicData" / "Game.dat").write_bytes(b"dat")
        (self.game / "Data" / "Thumbs.db").write_bytes(b"junk")
        (self.game / "Game.exe").write_bytes(icon_exe())
        self.exe = self.root / "wolf-desktop.exe"
        self.exe.write_bytes(b"MZ engine")
        self.out = self.root / "dist"

    def tearDown(self):
        self.dir.cleanup()

    def names(self, folder):
        return sorted(p.name for p in folder.iterdir())

    def assemble(self, game=None, data="Data"):
        game = game or self.game
        release = self.out / "My Game"
        return package_desktop.assemble_release(game, game / data if data else None, release, self.exe)


class AssembleTest(GameFolder):
    def test_the_release_is_game_exe_ini_and_data(self):
        (self.game / "Game.ini").write_bytes(b"[DEFAULT]\r\nStart=1\r\n")
        release = self.assemble()
        self.assertEqual(self.names(release), ["Data", "Game.exe", "Game.ini"])
        self.assertEqual((release / "Game.exe").read_bytes(), b"MZ engine")
        self.assertEqual((release / "Game.ini").read_bytes(), b"[DEFAULT]\r\nStart=1\r\n")
        self.assertEqual((release / "Data" / "BasicData" / "Game.dat").read_bytes(), b"dat")
        self.assertFalse((release / "Data" / "Thumbs.db").exists())

    def test_a_game_without_ini_gets_the_default_one(self):
        ini = (self.assemble() / "Game.ini").read_bytes()
        self.assertTrue(ini.startswith(b"[DEFAULT]\r\n"))
        self.assertIn(b"WindowModeFlag=1\r\n", ini)

    def test_no_batch_files_no_logs_no_scripts(self):
        (self.game / "play.bat").write_bytes(b"@echo off")
        (self.game / "Log.txt").write_bytes(b"debug")
        (self.game / "debug.log").write_bytes(b"debug")
        (self.game / "Config.exe").write_bytes(b"MZ")
        release = self.assemble()
        self.assertEqual(self.names(release), ["Data", "Game.exe", "Game.ini"])
        files = [p for p in release.rglob("*") if p.is_file()]
        self.assertEqual([p for p in files if p.suffix.lower() in package_desktop.FORBIDDEN_EXTENSIONS], [])

    def test_the_documents_beside_the_game_are_copied(self):
        for name, content in [
            ("Readme.txt", b"read me"), ("manual.HTML", b"<p>"), ("About.md", b"# about"),
            ("notes.htm", b"<p>"), ("Credits.png", b"not a doc"), ("Log.txt", b"log"),
        ]:
            (self.game / name).write_bytes(content)
        (self.game / "docs").mkdir()
        (self.game / "docs" / "inner.txt").write_bytes(b"inner")
        release = self.assemble()
        self.assertEqual(
            self.names(release),
            ["About.md", "Data", "Game.exe", "Game.ini", "Readme.txt", "manual.HTML", "notes.htm"],
        )
        self.assertEqual((release / "Readme.txt").read_bytes(), b"read me")

    def test_fonts_and_soundfonts_beside_the_game_are_copied(self):
        for name in ("Custom.ttf", "SubFont.OTF", "Sound.sf2", "Wrapped.ttf.wolfx"):
            (self.game / name).write_bytes(b"font-data")
        release = self.assemble()
        self.assertEqual(
            self.names(release),
            ["Custom.ttf", "Data", "Game.exe", "Game.ini", "Sound.sf2", "SubFont.OTF", "Wrapped.ttf.wolfx"],
        )
        self.assertEqual((release / "Custom.ttf").read_bytes(), b"font-data")

    def test_game_ini_is_not_copied_as_a_document_twice_and_is_not_changed(self):
        (self.game / "game.ini").write_bytes(b"x=1")
        release = self.assemble()
        self.assertEqual((release / "Game.ini").read_bytes(), b"x=1")
        self.assertEqual(self.names(release).count("Game.ini"), 1)

    def test_archive_games_ship_their_wolf_files(self):
        archive_game = self.root / "src" / "Archived"
        archive_game.mkdir()
        for name in ("Data.wolf", "SE.wolf"):
            (archive_game / name).write_bytes(name.encode())
        release = package_desktop.assemble_release(archive_game, None, self.out / "Archived", self.exe)
        self.assertEqual(self.names(release), ["Data.wolf", "Game.exe", "Game.ini", "SE.wolf"])
        self.assertEqual((release / "SE.wolf").read_bytes(), b"SE.wolf")

    def test_an_earlier_release_is_replaced_not_merged(self):
        stale = self.out / "My Game"
        stale.mkdir(parents=True)
        (stale / "play.bat").write_bytes(b"old")
        release = self.assemble()
        self.assertEqual(self.names(release), ["Data", "Game.exe", "Game.ini"])

    def test_the_games_own_folder_is_never_replaced(self):
        with self.assertRaises(ValueError):
            package_desktop.assemble_release(self.game, self.game / "Data", self.game, self.exe)
        with self.assertRaises(ValueError):
            package_desktop.assemble_release(self.game, self.game / "Data", self.game.parent, self.exe)
        self.assertTrue((self.game / "Game.exe").is_file())

    def test_check_clean_names_the_offenders(self):
        release = self.assemble()
        (release / "play-default.bat").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "play-default.bat"):
            package_desktop.check_clean(release)


class VersionRecordTest(GameFolder):
    """The record of the game's build: a release has the engine's Game.exe, and the game's
    saves are numbered by the version of the game's own."""

    def record(self, release, folder="Data"):
        path = release / folder / "easywolf-exe-version.txt"
        return path.read_bytes() if path.is_file() else None

    def test_a_release_records_the_build_of_the_executable_it_leaves_behind(self):
        (self.game / "Game.exe").write_bytes(versioned_exe(3, 346))
        self.assertEqual(self.record(self.assemble()), b"3.346\n")

    def test_a_record_the_game_has_is_kept(self):
        (self.game / "Game.exe").write_bytes(versioned_exe(3, 346))
        (self.game / "Data" / "easywolf-exe-version.txt").write_bytes(b"3.303\n")
        self.assertEqual(self.record(self.assemble()), b"3.303\n")

    def test_an_archive_game_records_it_at_the_top_from_gamepro(self):
        (self.game / "Game.exe").unlink()
        shutil.rmtree(self.game / "Data")
        (self.game / "Data.wolf").write_bytes(b"archive")
        (self.game / "gamepro.EXE").write_bytes(versioned_exe(3, 396))
        self.assertEqual(self.record(self.assemble(data=None), "."), b"3.396\n")
        # Beside the archives, an earlier record wins and is written once.
        (self.game / "easywolf-exe-version.txt").write_bytes(b"3.303\n")
        self.assertEqual(self.record(self.assemble(data=None), "."), b"3.303\n")

    def test_without_a_v3_executable_there_is_no_record(self):
        self.assertIsNone(self.record(self.assemble()))
        (self.game / "Game.exe").write_bytes(versioned_exe(0, 2))
        self.assertIsNone(self.record(self.assemble()))


class ResolveTest(GameFolder):
    def test_the_games_folder_and_its_data_folder_name_the_same_game(self):
        self.assertEqual(package_desktop.resolve_game(self.game), (self.game, self.game / "Data"))
        self.assertEqual(package_desktop.resolve_game(self.game / "Data"), (self.game, self.game / "Data"))

    def test_a_data_folder_is_found_in_any_letter_case(self):
        lower = self.root / "lower"
        (lower / "data").mkdir(parents=True)
        self.assertEqual(package_desktop.resolve_game(lower), (lower, lower / "data"))

    def test_an_archive_only_game_has_no_data_folder(self):
        folder = self.root / "arch"
        folder.mkdir()
        (folder / "Data.wolf").write_bytes(b"")
        self.assertEqual(package_desktop.resolve_game(folder), (folder, None))

    def test_a_folder_that_is_no_game_or_is_missing_is_refused(self):
        empty = self.root / "empty"
        empty.mkdir()
        with self.assertRaises(ValueError):
            package_desktop.resolve_game(empty)
        with self.assertRaises(ValueError):
            package_desktop.resolve_game(self.root / "missing")

    def test_folder_names_are_safe(self):
        safe = package_desktop.safe_folder_name
        self.assertEqual(safe('Sample: Game? <2>', "x"), "Sample Game 2")
        self.assertEqual(safe("a/b\\c", "x"), "a b c")
        self.assertEqual(safe("ゲーム 名", "x"), "ゲーム 名")
        self.assertEqual(safe("  ...  ", "fallback"), "fallback")
        self.assertEqual(safe("", "fallback"), "fallback")
        self.assertEqual(safe("CON", "x"), "CON_")
        self.assertLessEqual(len(safe("a" * 500, "x")), 120)


class PackageTest(GameFolder):
    def package(self, title, build=None):
        calls = []

        def fake_build(target_dir, icon=None):
            calls.append((target_dir, pathlib.Path(icon).read_bytes()))
            return self.exe

        release = package_desktop.package(
            self.game, self.out, self.root / "target", build=build or fake_build,
            title_of=lambda *_: title,
        )
        return release, calls

    def test_the_release_is_named_after_the_title_and_built_with_the_games_icon(self):
        release, calls = self.package("My: Title")
        self.assertEqual(release, self.out / "My Title")
        self.assertEqual(self.names(release), ["Data", "Game.exe", "Game.ini"])
        self.assertEqual(calls[0][1], pe_icon.extract_ico(icon_exe()))

    def test_without_a_title_the_folder_name_is_used(self):
        release, _ = self.package(None)
        self.assertEqual(release, self.out / "My Game")

    def test_a_game_without_a_game_exe_is_built_with_the_generic_icon(self):
        (self.game / "Game.exe").unlink()
        _, calls = self.package("T")
        self.assertEqual(calls[0][1], package_desktop_generic())

    def test_a_failed_build_leaves_the_earlier_release_alone(self):
        earlier = self.out / "T"
        earlier.mkdir(parents=True)
        (earlier / "Game.exe").write_bytes(b"old")

        def broken(*_, **__):
            raise build_windows.BuildError("the build failed")

        with self.assertRaises(build_windows.BuildError):
            self.package("T", build=broken)
        self.assertEqual((earlier / "Game.exe").read_bytes(), b"old")

    def test_main_reports_errors_and_returns_one(self):
        with mock.patch.object(package_desktop, "package", side_effect=ValueError("nope")):
            self.assertEqual(package_desktop.main(["--game", str(self.game)]), 1)
        with mock.patch.object(package_desktop, "package") as package:
            self.assertEqual(package_desktop.main(["--game", str(self.game), "--out-dir", str(self.out)]), 0)
            self.assertEqual(package.call_args.args[1], self.out)


class LinuxReleaseTest(GameFolder):
    def assemble(self, title="My Game", icon=None):
        icon = icon if icon is not None else b"\x89PNG\r\n\x1a\nicon"
        return package_desktop.assemble_linux(
            self.game, self.game / "Data", self.out / title, self.exe, title, icon
        )

    def test_the_release_is_game_ini_data_icon_and_launcher(self):
        (self.game / "Game.ini").write_bytes(b"[DEFAULT]\r\nStart=1\r\n")
        release = self.assemble()
        self.assertEqual(self.names(release), ["Data", "Game", "Game.ini", "icon.png", "my-game.desktop"])
        self.assertEqual((release / "Game").read_bytes(), b"MZ engine")
        if sys.platform != "win32":  # Windows has no execute permission bits
            self.assertTrue((release / "Game").stat().st_mode & 0o111 == 0o111)
        self.assertEqual((release / "Game.ini").read_bytes(), b"[DEFAULT]\r\nStart=1\r\n")
        self.assertEqual((release / "Data" / "BasicData" / "Game.dat").read_bytes(), b"dat")
        self.assertFalse((release / "Data" / "Thumbs.db").exists())
        self.assertEqual((release / "icon.png").read_bytes(), b"\x89PNG\r\n\x1a\nicon")

    def test_the_desktop_entry_is_a_freedesktop_launcher(self):
        entry = (self.assemble("Sample Game") / "sample-game.desktop").read_text(encoding="utf-8")
        self.assertEqual(
            entry,
            "[Desktop Entry]\nType=Application\nName=Sample Game\nExec=./Game\n"
            "Icon=icon\nTerminal=false\nCategories=Game;\n",
        )

    def test_a_title_with_no_ascii_letters_falls_back_to_a_plain_launcher_name(self):
        release = self.assemble("ゲーム")
        self.assertEqual(self.names(release), ["Data", "Game", "Game.ini", "game.desktop", "icon.png"])
        self.assertIn("Name=ゲーム\n", (release / "game.desktop").read_text(encoding="utf-8"))

    def test_documents_are_copied_and_scripts_and_logs_are_not(self):
        (self.game / "Readme.txt").write_bytes(b"read me")
        (self.game / "play.sh").write_bytes(b"#!/bin/sh")
        (self.game / "debug.log").write_bytes(b"debug")
        release = self.assemble()
        self.assertEqual((release / "Readme.txt").read_bytes(), b"read me")
        self.assertNotIn("play.sh", self.names(release))
        self.assertNotIn("debug.log", self.names(release))

    def test_a_game_without_ini_gets_the_default_one(self):
        self.assertTrue((self.assemble() / "Game.ini").read_bytes().startswith(b"[DEFAULT]\r\n"))

    def test_archive_games_ship_their_wolf_files(self):
        archived = self.root / "src" / "Archived"
        archived.mkdir()
        (archived / "Data.wolf").write_bytes(b"D")
        release = package_desktop.assemble_linux(
            archived, None, self.out / "Archived", self.exe, "Archived", b"png"
        )
        self.assertEqual(
            self.names(release), ["Data.wolf", "Game", "Game.ini", "archived.desktop", "icon.png"]
        )

    def test_check_clean_refuses_a_stray_script(self):
        release = self.assemble()
        (release / "run.sh").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "run.sh"):
            package_desktop.check_clean(release)

    def test_the_games_own_folder_is_never_replaced(self):
        with self.assertRaises(ValueError):
            package_desktop.assemble_linux(self.game, self.game / "Data", self.game, self.exe, "T", b"p")


class MacosBundleTest(GameFolder):
    def assemble(self, title="My Game", icon=None):
        icon = icon if icon is not None else b"\x89PNG\r\n\x1a\nicon"
        return package_desktop.assemble_macos(
            self.game, self.game / "Data", self.out / f"{title}.app", self.exe, title, icon
        )

    def test_the_bundle_has_the_app_layout(self):
        (self.game / "Game.ini").write_bytes(b"x=1")
        (self.game / "Readme.txt").write_bytes(b"read me")
        app = self.assemble()
        contents = app / "Contents"
        self.assertEqual(self.names(app), ["Contents"])
        self.assertEqual(self.names(contents), ["Info.plist", "MacOS", "Resources"])
        self.assertEqual(self.names(contents / "MacOS"), ["Game"])
        self.assertEqual((contents / "MacOS" / "Game").read_bytes(), b"MZ engine")
        if sys.platform != "win32":  # Windows has no execute permission bits
            self.assertTrue((contents / "MacOS" / "Game").stat().st_mode & 0o111 == 0o111)
        resources = contents / "Resources"
        self.assertEqual(self.names(resources), ["Data", "Game.ini", "Readme.txt", "icon.png"])
        self.assertEqual((resources / "Data" / "BasicData" / "Game.dat").read_bytes(), b"dat")
        self.assertFalse((resources / "Data" / "Thumbs.db").exists())
        self.assertEqual((resources / "Game.ini").read_bytes(), b"x=1")
        self.assertEqual((resources / "icon.png").read_bytes(), b"\x89PNG\r\n\x1a\nicon")

    def test_info_plist_is_valid_xml_with_the_bundle_keys(self):
        import plistlib

        plist = self.assemble("Sample Game") / "Contents" / "Info.plist"
        ElementTree.parse(plist)  # well-formed XML
        info = plistlib.loads(plist.read_bytes())
        self.assertEqual(
            info,
            {
                "CFBundleExecutable": "Game",
                "CFBundleIdentifier": "com.easywolf.game.sample-game",
                "CFBundleName": "Sample Game",
                "CFBundleDisplayName": "Sample Game",
                "CFBundlePackageType": "APPL",
                "CFBundleVersion": "1.0.0",
                "CFBundleShortVersionString": "1.0.0",
                "CFBundleIconFile": "icon",
            },
        )
        self.assertTrue(plist.read_text(encoding="utf-8").startswith('<?xml version="1.0" encoding="UTF-8"?>\n'))

    @unittest.skipIf(sys.platform == "win32", "< and > are not allowed in Windows file names")
    def test_markup_in_a_title_is_escaped_in_the_plist(self):
        import plistlib

        app = self.assemble("Tom & <Jerry>")
        info = plistlib.loads((app / "Contents" / "Info.plist").read_bytes())
        self.assertEqual(info["CFBundleName"], "Tom & <Jerry>")
        self.assertEqual(info["CFBundleIdentifier"], "com.easywolf.game.tom-jerry")

    def test_archive_games_ship_their_wolf_files_in_resources(self):
        archived = self.root / "src" / "Archived"
        archived.mkdir()
        (archived / "Data.wolf").write_bytes(b"D")
        app = package_desktop.assemble_macos(
            archived, None, self.out / "Archived.app", self.exe, "Archived", b"png"
        )
        self.assertEqual(
            self.names(app / "Contents" / "Resources"), ["Data.wolf", "Game.ini", "icon.png"]
        )

    def test_an_earlier_bundle_is_replaced_and_the_games_folder_is_safe(self):
        stale = self.out / "My Game.app"
        (stale / "Contents").mkdir(parents=True)
        (stale / "Contents" / "old.sh").write_bytes(b"old")
        app = self.assemble()
        self.assertFalse((app / "Contents" / "old.sh").exists())
        with self.assertRaises(ValueError):
            package_desktop.assemble_macos(self.game, self.game / "Data", self.game, self.exe, "T", b"p")

    def test_scripts_and_logs_are_not_bundled(self):
        (self.game / "run.sh").write_bytes(b"")
        (self.game / "Log.txt").write_bytes(b"log")
        app = self.assemble()
        self.assertEqual(self.names(app / "Contents" / "Resources"), ["Data", "Game.ini", "icon.png"])


class SlugTest(unittest.TestCase):
    def test_slugs_are_lowercase_ascii_words_joined_by_hyphens(self):
        slug = package_desktop.slug_of
        self.assertEqual(slug("Sample Game"), "sample-game")
        self.assertEqual(slug("  Tom & <Jerry>!  "), "tom-jerry")
        self.assertEqual(slug("Ib 2"), "ib-2")
        self.assertEqual(slug("ゲーム"), "game")
        self.assertEqual(slug(""), "game")


class PngIconTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name).resolve()

    def tearDown(self):
        self.dir.cleanup()

    def test_the_games_own_icon_becomes_a_png(self):
        exe = self.root / "Game.exe"
        exe.write_bytes(icon_exe())
        png, found = package_desktop.icon_png(exe)
        self.assertEqual(found.kind, pe_icon.CUSTOM)
        image = icon_image.decode_png(png)
        self.assertEqual((image.width, image.height), (2, 2))
        self.assertEqual(image.pixel(0, 0), RED)

    def test_no_game_exe_gets_the_generic_png(self):
        png, found = package_desktop.icon_png(None)
        self.assertNotEqual(found.kind, pe_icon.CUSTOM)
        image = icon_image.decode_png(png)
        self.assertEqual((image.width, image.height), (256, 256))

    def test_a_garbage_executable_gets_the_generic_png(self):
        exe = self.root / "Game.exe"
        exe.write_bytes(b"garbage")
        png, found = package_desktop.icon_png(exe)
        self.assertNotEqual(found.kind, pe_icon.CUSTOM)
        self.assertEqual(png, package_desktop.icon_png(None)[0])


class NativeBuildTest(unittest.TestCase):
    def test_the_native_build_is_a_release_cargo_build_of_wolf_desktop(self):
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(package_desktop.subprocess, "run") as run:
            run.return_value = mock.Mock(returncode=0)
            exe = package_desktop.build_native(pathlib.Path(tmp) / "target")
        command = run.call_args.args[0]
        self.assertEqual(command[:4], ["cargo", "build", "--release", "-p"])
        self.assertIn("wolf-desktop", command)
        self.assertEqual(command[command.index("--target-dir") + 1], str(pathlib.Path(tmp) / "target"))
        self.assertEqual(exe, pathlib.Path(tmp) / "target" / "release" / "wolf-desktop")

    def test_a_failed_native_build_is_a_build_error(self):
        with mock.patch.object(package_desktop.subprocess, "run", return_value=mock.Mock(returncode=101)):
            with self.assertRaises(build_windows.BuildError):
                package_desktop.build_native(pathlib.Path("t"))


class PlatformPackageTest(GameFolder):
    def package(self, platform, title="My: Title"):
        calls = []

        def fake_build(target_dir, **kwargs):
            calls.append((target_dir, kwargs))
            return self.exe

        with mock.patch.object(build_windows, "cross_build", side_effect=AssertionError("cross-build")), \
                mock.patch.object(package_desktop, "build_native", side_effect=AssertionError("native build")):
            release = package_desktop.package(
                self.game, self.out, self.root / "target", platform=platform,
                build=fake_build, title_of=lambda *_: title,
            )
        return release, calls

    def test_linux_packages_a_folder_named_after_the_title(self):
        release, calls = self.package("linux")
        self.assertEqual(release, self.out / "My Title")
        self.assertEqual(self.names(release), ["Data", "Game", "Game.ini", "icon.png", "my-title.desktop"])
        self.assertEqual(calls, [(self.root / "target", {})])
        image = icon_image.decode_png((release / "icon.png").read_bytes())
        self.assertEqual(image.pixel(0, 0), RED)  # the game's own icon

    def test_macos_packages_an_app_bundle_named_after_the_title(self):
        release, calls = self.package("macos")
        self.assertEqual(release, self.out / "My Title.app")
        self.assertEqual(self.names(release / "Contents"), ["Info.plist", "MacOS", "Resources"])
        self.assertEqual(calls, [(self.root / "target", {})])

    def test_windows_is_still_the_default(self):
        calls = []

        def fake_build(target_dir, icon=None):
            calls.append(icon)
            return self.exe

        release = package_desktop.package(
            self.game, self.out, self.root / "target", build=fake_build, title_of=lambda *_: "T"
        )
        self.assertEqual(self.names(release), ["Data", "Game.exe", "Game.ini"])
        self.assertIsNotNone(calls[0])

    def test_an_unknown_platform_is_refused(self):
        with self.assertRaises(ValueError):
            self.package("beos")

    def test_the_default_build_of_each_platform(self):
        self.assertIs(package_desktop.default_build("windows"), build_windows.cross_build)
        self.assertIs(package_desktop.default_build("linux"), package_desktop.build_native)
        self.assertIs(package_desktop.default_build("macos"), package_desktop.build_native)

    def test_main_takes_a_platform(self):
        with mock.patch.object(package_desktop, "package") as package:
            self.assertEqual(
                package_desktop.main(["--game", str(self.game), "--platform", "linux"]), 0
            )
            self.assertEqual(package.call_args.kwargs["platform"], "linux")
            package_desktop.main(["--game", str(self.game)])
            self.assertEqual(package.call_args.kwargs["platform"], "windows")
        with self.assertRaises(SystemExit):
            package_desktop.main(["--game", str(self.game), "--platform", "beos"])


class PrebuiltTest(GameFolder):
    """--prebuilt / --template: no cargo, no cross-build, no llvm-rc."""

    def setUp(self):
        super().setUp()
        self.wd = self.root / "wolf-desktop"
        self.wd.write_bytes(b"#!wd")
        self.no_build = [
            mock.patch.object(build_windows, "cross_build", side_effect=AssertionError("cross-build")),
            mock.patch.object(build_windows, "compile_icon_resource", side_effect=AssertionError("llvm-rc")),
            mock.patch.object(package_desktop, "build_native", side_effect=AssertionError("native build")),
        ]
        for patch in self.no_build:
            patch.start()
            self.addCleanup(patch.stop)

    def prebuilt(self, platform="linux", **kwargs):
        return package_desktop.package_prebuilt(
            self.game, self.out, platform=platform, title_of=lambda *_: "My: Title", **kwargs
        )

    def no_wolf_desktop(self):
        patch = mock.patch.object(package_apk.shutil, "which", return_value=None)
        patch.start()
        self.addCleanup(patch.stop)
        local = mock.patch.object(package_apk, "ROOT", self.root)
        local.start()
        self.addCleanup(local.stop)

    def test_the_flags_are_parsed(self):
        with mock.patch.object(package_desktop, "package_prebuilt", return_value=self.out) as prebuilt, \
                mock.patch.object(package_desktop, "package", side_effect=AssertionError("source build")):
            code = package_desktop.main(["--game", str(self.game), "--prebuilt", "--platform", "macos",
                                         "--wolf-desktop", str(self.wd)])
            self.assertEqual(code, 0)
            self.assertEqual(prebuilt.call_args.kwargs["platform"], "macos")
            self.assertEqual(prebuilt.call_args.kwargs["wolf_desktop"], self.wd)
            self.assertIsNone(prebuilt.call_args.kwargs["template"])
            package_desktop.main(["--game", str(self.game), "--template", str(self.root)])
            self.assertEqual(prebuilt.call_args.kwargs["template"], self.root)  # --template implies it

    def test_without_the_flags_the_source_build_is_unchanged(self):
        with mock.patch.object(package_desktop, "package_prebuilt", side_effect=AssertionError("prebuilt")), \
                mock.patch.object(package_desktop, "package") as package:
            self.assertEqual(package_desktop.main(["--game", str(self.game)]), 0)
            self.assertEqual(package.call_args.kwargs["platform"], "windows")

    def test_a_template_folder_is_delegated_to_wolf_desktop(self):
        templates = self.root / "templates"
        templates.mkdir()
        run = mock.Mock(return_value=mock.Mock(returncode=0))
        result = self.prebuilt("windows", template=templates, wolf_desktop=self.wd, compress="lossless", run=run)
        self.assertEqual(result, self.out)
        command = run.call_args.args[0]
        self.assertEqual(command[:2], [str(self.wd), "--pack"])
        self.assertEqual(command[2], str(self.game.resolve()))
        self.assertEqual(command[command.index("--targets") + 1], "windows")
        self.assertEqual(command[command.index("--out") + 1], str(self.out))
        self.assertEqual(command[command.index("--template-dir") + 1], str(templates))
        self.assertEqual(command[command.index("--compress") + 1], "lossless")

    def test_no_template_leaves_wolf_desktop_to_its_cache(self):
        run = mock.Mock(return_value=mock.Mock(returncode=0))
        self.prebuilt("linux", wolf_desktop=self.wd, run=run)
        command = run.call_args.args[0]
        self.assertNotIn("--template-dir", command)
        self.assertNotIn("--compress", command)

    def test_a_failed_wolf_desktop_is_an_error(self):
        run = mock.Mock(return_value=mock.Mock(returncode=2))
        with self.assertRaisesRegex(ValueError, "failed"):
            self.prebuilt(wolf_desktop=self.wd, run=run)
        run = mock.Mock(side_effect=OSError(8, "Exec format error"))
        with self.assertRaisesRegex(ValueError, "could not run"):
            self.prebuilt(wolf_desktop=self.wd, run=run)

    def test_neither_wolf_desktop_nor_a_template_says_what_to_give(self):
        self.no_wolf_desktop()
        with self.assertRaisesRegex(ValueError, "--wolf-desktop"):
            self.prebuilt("linux", run=mock.Mock(side_effect=AssertionError("run")))

    def test_a_missing_template_is_refused(self):
        with self.assertRaisesRegex(ValueError, "was not found"):
            self.prebuilt(template=self.root / "nope.exe", wolf_desktop=self.wd)

    def test_a_missing_wolf_desktop_path_is_refused(self):
        with self.assertRaisesRegex(ValueError, "not found"):
            self.prebuilt(wolf_desktop=self.root / "nope")

    def test_a_linux_template_file_is_assembled_without_wolf_desktop(self):
        template = self.root / "easywolf-linux-x86_64"
        template.write_bytes(b"ELF engine")
        run = mock.Mock(side_effect=AssertionError("run"))
        release = self.prebuilt("linux", template=template, wolf_desktop=self.wd, run=run)
        self.assertEqual(release, self.out / "My Title")
        self.assertEqual(self.names(release), ["Data", "Game", "Game.ini", "icon.png", "my-title.desktop"])
        self.assertEqual((release / "Game").read_bytes(), b"ELF engine")

    def test_a_windows_template_file_becomes_game_exe(self):
        template = self.root / "easywolf-windows-x86_64.exe"
        template.write_bytes(b"MZ template")
        release = self.prebuilt("windows", template=template)
        self.assertEqual(self.names(release), ["Data", "Game.exe", "Game.ini"])
        self.assertEqual((release / "Game.exe").read_bytes(), b"MZ template")

    def test_a_template_folder_without_wolf_desktop_picks_the_platform_file(self):
        self.no_wolf_desktop()
        templates = self.root / "templates"
        templates.mkdir()
        (templates / "easywolf-linux-arm64").write_bytes(b"arm")
        (templates / "easywolf-linux-x86_64").write_bytes(b"x86")
        release = self.prebuilt("linux", template=templates)
        self.assertEqual((release / "Game").read_bytes(), b"x86")
        with self.assertRaisesRegex(ValueError, "no windows template"):
            self.prebuilt("windows", template=templates)

    def test_a_macos_template_zip_gives_its_engine_to_the_bundle(self):
        template = self.root / "easywolf-macos-universal.zip"
        with zipfile.ZipFile(template, "w") as archive:
            archive.writestr("EasyWolf.app/Contents/Info.plist", "plist")
            archive.writestr("EasyWolf.app/Contents/MacOS/wolf-desktop", b"MACHO")
        release = self.prebuilt("macos", template=template)
        self.assertEqual(release, self.out / "My Title.app")
        self.assertEqual((release / "Contents" / "MacOS" / "Game").read_bytes(), b"MACHO")
        empty = self.root / "empty.zip"
        with zipfile.ZipFile(empty, "w") as archive:
            archive.writestr("readme.txt", "x")
        with self.assertRaisesRegex(ValueError, "no engine executable"):
            self.prebuilt("macos", template=empty)

    def test_an_unknown_platform_is_refused(self):
        with self.assertRaisesRegex(ValueError, "unknown platform"):
            self.prebuilt("beos", wolf_desktop=self.wd)

    def test_main_reports_an_error_and_exits_1(self):
        self.no_wolf_desktop()
        self.assertEqual(package_desktop.main(["--game", str(self.game), "--prebuilt"]), 1)


if __name__ == "__main__":
    unittest.main()
