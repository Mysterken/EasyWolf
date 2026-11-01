#!/usr/bin/env python3
# tools/test_package_desktop.py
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
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import build_windows  # noqa: E402
import icon_image  # noqa: E402
import package_desktop  # noqa: E402
import pe_icon  # noqa: E402
from test_pe_icon import RED, dib32, exe_with_icon, pe_file, pixels_of  # noqa: E402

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
        self.root = pathlib.Path(self.dir.name)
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
        self.root = pathlib.Path(self.dir.name)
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
        self.root = pathlib.Path(self.dir.name)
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
        self.assertEqual(safe('Mad: Father? <2>', "x"), "a v2.x Wolf game 2")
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


if __name__ == "__main__":
    unittest.main()
