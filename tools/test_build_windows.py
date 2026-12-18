#!/usr/bin/env python3
# Tests of the Windows test-package builder (tools/build_windows.py): the MSVC and
# Windows SDK detection on a fake drive, the compiler shims, the batch files and
# the package folder. Nothing is compiled.
#
#   python3 -m unittest tools/test_build_windows.py        (or `just test-tools`)
import os
import pathlib
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import build_windows  # noqa: E402


def touch(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"")


class FakeDrive(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)
        self.programs = self.root / "Program Files"
        self.programs_x86 = self.root / "Program Files (x86)"

    def tearDown(self):
        self.dir.cleanup()

    def msvc(self, base, year, edition, version, complete=True):
        tools = base / "Microsoft Visual Studio" / year / edition / "VC" / "Tools" / "MSVC" / version
        if complete:
            touch(tools / "lib" / "x64" / "libcmt.lib")
            touch(tools / "include" / "vcruntime.h")
        else:
            tools.mkdir(parents=True)
        return tools

    def sdk(self, version, um=True, ucrt=True, include=True):
        kits = self.programs_x86 / "Windows Kits" / "10"
        if um:
            touch(kits / "Lib" / version / "um" / "x64" / "kernel32.lib")
        if ucrt:
            touch(kits / "Lib" / version / "ucrt" / "x64" / "ucrt.lib")
        if include:
            for part in ("um", "ucrt", "shared", "winrt"):
                touch(kits / "Include" / version / part / "x.h")
        return kits


class FindMsvcTest(FakeDrive):
    def roots(self):
        return [self.programs, self.programs_x86]

    def test_the_newest_complete_toolset_wins(self):
        self.msvc(self.programs_x86, "2019", "BuildTools", "14.29.30133")
        newest = self.msvc(self.programs, "2022", "Community", "14.43.34808")
        self.msvc(self.programs, "2022", "Community", "14.50.99999", complete=False)
        self.assertEqual(build_windows.find_msvc(self.roots()), newest)

    def test_versions_compare_numerically_not_as_text(self):
        self.msvc(self.programs, "2022", "Community", "14.9.1")
        newer = self.msvc(self.programs, "2022", "Community", "14.10.1")
        self.assertEqual(build_windows.find_msvc(self.roots()), newer)

    def test_a_missing_installation_is_a_clear_error(self):
        with self.assertRaises(build_windows.BuildError) as raised:
            build_windows.find_msvc(self.roots())
        text = str(raised.exception)
        self.assertIn("MSVC", text)
        self.assertIn("Visual Studio", text)
        self.assertIn(str(self.programs), text)

    def test_an_incomplete_toolset_is_not_used(self):
        self.msvc(self.programs, "2022", "Community", "14.43.34808", complete=False)
        with self.assertRaises(build_windows.BuildError):
            build_windows.find_msvc(self.roots())


class FindSdkTest(FakeDrive):
    def test_the_newest_version_with_the_x64_libraries_wins(self):
        self.sdk("10.0.19041.0")
        kits = self.sdk("10.0.22621.0")
        # A newer version without the libraries is skipped.
        self.sdk("10.0.26100.0", um=False, ucrt=False)
        found = build_windows.find_sdk(self.programs_x86)
        self.assertEqual(found, (kits, "10.0.22621.0"))

    def test_a_version_needs_its_headers_too(self):
        self.sdk("10.0.22621.0", include=False)
        with self.assertRaises(build_windows.BuildError):
            build_windows.find_sdk(self.programs_x86)

    def test_a_missing_sdk_is_a_clear_error(self):
        with self.assertRaises(build_windows.BuildError) as raised:
            build_windows.find_sdk(self.programs_x86)
        text = str(raised.exception)
        self.assertIn("Windows SDK", text)
        self.assertIn("Windows Kits", text)


class EnvironmentTest(FakeDrive):
    def test_lib_and_include_list_the_msvc_and_sdk_folders(self):
        msvc = self.msvc(self.programs, "2022", "Community", "14.43.34808")
        kits = self.sdk("10.0.22621.0")
        lib, include = build_windows.lib_and_include(msvc, kits, "10.0.22621.0")
        lib_dirs = lib.split(";")
        include_dirs = include.split(";")
        self.assertEqual(lib_dirs[0], str(msvc / "lib" / "x64"))
        self.assertIn(str(kits / "Lib" / "10.0.22621.0" / "um" / "x64"), lib_dirs)
        self.assertIn(str(kits / "Lib" / "10.0.22621.0" / "ucrt" / "x64"), lib_dirs)
        self.assertEqual(include_dirs[0], str(msvc / "include"))
        for part in ("ucrt", "um", "shared", "winrt"):
            self.assertIn(str(kits / "Include" / "10.0.22621.0" / part), include_dirs)
        self.assertEqual(len(lib_dirs), 3)
        self.assertEqual(len(include_dirs), 5)


class ShimsTest(unittest.TestCase):
    def test_the_shims_are_named_for_the_tools_cc_looks_for(self):
        with tempfile.TemporaryDirectory() as tmp:
            clang = pathlib.Path(tmp) / "clang-18"
            archiver = pathlib.Path(tmp) / "llvm-lib-18"
            for tool in (clang, archiver):
                tool.write_bytes(b"")
            shims = pathlib.Path(tmp) / "shims"
            cc, lib = build_windows.make_shims(shims, clang, archiver)
            self.assertEqual(cc, shims / "clang-cl")
            self.assertEqual(lib, shims / "lib.exe")
            self.assertTrue(cc.is_symlink() and lib.is_symlink())
            self.assertEqual(os.path.realpath(cc), os.path.realpath(clang))
            self.assertEqual(os.path.realpath(lib), os.path.realpath(archiver))
            # Made again over the old ones.
            build_windows.make_shims(shims, clang, archiver)

    def test_the_newest_installed_tool_is_chosen(self):
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = pathlib.Path(tmp)
            for name in ("clang-14", "clang-18", "clang-9", "clang", "clang++-18"):
                (bin_dir / name).write_bytes(b"")
            self.assertEqual(
                build_windows.newest_tool("clang", [bin_dir]), bin_dir / "clang-18"
            )
            self.assertIsNone(build_windows.newest_tool("llvm-lib", [bin_dir]))
            (bin_dir / "llvm-lib").write_bytes(b"")
            self.assertEqual(
                build_windows.newest_tool("llvm-lib", [bin_dir]), bin_dir / "llvm-lib"
            )


class PackageTest(unittest.TestCase):
    def test_every_batch_file_runs_the_game_with_a_log_and_its_flags(self):
        names = [name for name, _flags, _note in build_windows.VARIANTS]
        self.assertEqual(
            names,
            [
                "play-default",
                "play-fifo-l1",
                "play-mailbox",
                "play-vsync-ticks",
                "play-precise-timer",
                "play-all-on",
                "play-nearest",
            ],
        )
        flags = {name: flags for name, flags, _note in build_windows.VARIANTS}
        self.assertEqual(flags["play-default"], [])
        self.assertEqual(
            flags["play-fifo-l1"], ["--present-mode", "fifo", "--frame-latency", "1"]
        )
        self.assertEqual(flags["play-mailbox"], ["--present-mode", "mailbox"])
        self.assertEqual(flags["play-vsync-ticks"], ["--tick-source", "vsync"])
        self.assertEqual(
            flags["play-precise-timer"], ["--timer", "precise", "--spin-ms", "2"]
        )
        self.assertEqual(
            flags["play-all-on"],
            ["--tick-source", "vsync", "--timer", "precise", "--frame-latency", "1"],
        )
        self.assertEqual(flags["play-nearest"], ["--scale-filter", "nearest"])

    def test_a_batch_file_sets_the_soundfont_the_game_and_the_log(self):
        text = build_windows.bat_text("play-fifo-l1", ["--present-mode", "fifo"], "A note.")
        self.assertIn('set "EASYWOLF_SOUNDFONT=%~dp0soundfont.sf2"', text)
        self.assertIn('if "%GAME%"==""', text)
        self.assertIn(r'set "GAME=C:\Games\SampleGame"', text)
        self.assertIn(r'--pacing-log "%~dp0logs\play-fifo-l1-%STAMP%.csv"', text)
        self.assertIn('--present-mode fifo', text)
        self.assertIn('"%GAME%"', text)
        self.assertIn('"%~dp0wolf-desktop.exe"', text)
        self.assertIn('mkdir "%~dp0logs"', text)
        self.assertIn("rem A note.", text)

    def test_batch_files_are_written_with_crlf_line_endings(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = pathlib.Path(tmp)
            build_windows.write_bat(out / "play-default.bat", "play-default", [], "Note.")
            raw = (out / "play-default.bat").read_bytes()
            self.assertIn(b"\r\n", raw)
            self.assertNotIn(b"\n", raw.replace(b"\r\n", b""))

    def test_the_package_holds_the_exe_the_soundfont_the_readme_and_the_batches(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = pathlib.Path(tmp)
            exe = tmp / "wolf-desktop.exe"
            exe.write_bytes(b"MZ")
            soundfont = tmp / "soundfont.sf2"
            soundfont.write_bytes(b"sf2")
            folder = build_windows.assemble_package(tmp / "dist", exe, soundfont)
            self.assertEqual(folder, tmp / "dist" / "EASYWolf-desktop-test")
            names = sorted(path.name for path in folder.iterdir())
            self.assertEqual(
                names,
                sorted(
                    ["wolf-desktop.exe", "soundfont.sf2", "README.txt"]
                    + [f"{name}.bat" for name, _f, _n in build_windows.VARIANTS]
                ),
            )
            readme = (folder / "README.txt").read_text()
            for name, _flags, _note in build_windows.VARIANTS:
                self.assertIn(f"{name}.bat", readme)
            self.assertIn("logs", readme)
            self.assertIn("summary.txt", readme)
            self.assertIn("SampleGame", readme)
            # A second run replaces the folder instead of mixing with the old one.
            (folder / "stale.txt").write_text("old")
            build_windows.assemble_package(tmp / "dist", exe, soundfont)
            self.assertFalse((folder / "stale.txt").exists())

    def test_no_game_is_bundled(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = pathlib.Path(tmp)
            exe = tmp / "wolf-desktop.exe"
            exe.write_bytes(b"MZ")
            soundfont = tmp / "soundfont.sf2"
            soundfont.write_bytes(b"sf2")
            folder = build_windows.assemble_package(tmp / "dist", exe, soundfont)
            suffixes = {path.suffix for path in folder.rglob("*") if path.is_file()}
            self.assertEqual(suffixes, {".exe", ".sf2", ".txt", ".bat"})


class CargoCommandTest(unittest.TestCase):
    def test_the_release_build_is_locked_and_static(self):
        command, env = build_windows.cargo_command(
            check=False,
            target_dir=pathlib.Path("/t/windows"),
            linker=pathlib.Path("/r/rust-lld"),
            cc=pathlib.Path("/s/clang-cl"),
            lib=pathlib.Path("/s/lib.exe"),
            lib_dirs="L",
            include_dirs="I",
        )
        self.assertEqual(
            command,
            [
                "cargo", "build", "--release", "--locked",
                "-p", "wolf-desktop", "--target", "x86_64-pc-windows-msvc",
            ],
        )
        self.assertEqual(
            env["RUSTFLAGS"], "-Ctarget-feature=+crt-static -Clinker-flavor=lld-link"
        )
        self.assertEqual(env["CARGO_TARGET_DIR"], str(pathlib.Path("/t/windows")))
        self.assertEqual(env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"], str(pathlib.Path("/r/rust-lld")))
        for name in ("CC", "CXX"):
            self.assertEqual(env[f"{name}_x86_64_pc_windows_msvc"], str(pathlib.Path("/s/clang-cl")))
        self.assertEqual(env["AR_x86_64_pc_windows_msvc"], str(pathlib.Path("/s/lib.exe")))
        self.assertEqual((env["LIB"], env["INCLUDE"]), ("L", "I"))

    def test_check_mode_runs_clippy_for_the_target(self):
        command, _env = build_windows.cargo_command(
            check=True,
            target_dir=pathlib.Path("/t"),
            linker=pathlib.Path("/r/rust-lld"),
            cc=pathlib.Path("/s/clang-cl"),
            lib=pathlib.Path("/s/lib.exe"),
            lib_dirs="L",
            include_dirs="I",
        )
        self.assertEqual(command[:3], ["cargo", "clippy", "--locked"])
        self.assertIn("-D", command)
        self.assertIn("warnings", command)


if __name__ == "__main__":
    unittest.main()
