#!/usr/bin/env python3
# tools/test_zip_game.py
# Tests of the game packer (tools/zip_game.py): the layout of the archive,
# `.wolf` archives packed as the files they are, the skip when it is current,
# and the repack when a file changed.
#
#   python3 -m unittest tools/test_zip_game.py        (or `just test-tools`)
import os
import pathlib
import sys
import tempfile
import unittest
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import zip_game  # noqa: E402


class ZipGameTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)
        data = self.root / "Game" / "Data"
        (data / "BasicData").mkdir(parents=True)
        (data / "BasicData" / "Game.dat").write_bytes(b"game")
        (data / "MapData").mkdir()
        (data / "MapData" / "Town.mps").write_bytes(b"town")
        self.data = data
        self.out = self.root / "out" / "game.zip"

    def tearDown(self):
        self.dir.cleanup()

    def test_the_data_folder_is_the_root_of_the_archive(self):
        self.assertEqual(zip_game.pack(self.data, str(self.out)), 2)
        with zipfile.ZipFile(self.out) as archive:
            self.assertEqual(
                archive.namelist(), ["Data/BasicData/Game.dat", "Data/MapData/Town.mps"]
            )
            self.assertEqual(archive.read("Data/MapData/Town.mps"), b"town")
        self.assertFalse(os.path.exists(str(self.out) + ".partial"))

    def test_a_current_archive_is_left_alone(self):
        zip_game.pack(self.data, str(self.out))
        self.assertIsNone(zip_game.pack(self.data, str(self.out)))

    def test_a_newer_file_repacks(self):
        zip_game.pack(self.data, str(self.out))
        newer = os.path.getmtime(self.out) + 10
        town = self.data / "MapData" / "Town.mps"
        town.write_bytes(b"new town")
        os.utime(town, (newer, newer))
        self.assertEqual(zip_game.pack(self.data, str(self.out)), 2)
        with zipfile.ZipFile(self.out) as archive:
            self.assertEqual(archive.read("Data/MapData/Town.mps"), b"new town")

    def test_another_game_repacks_even_when_the_archive_is_newer(self):
        zip_game.pack(self.data, str(self.out))
        other = self.root / "Other" / "Data"
        other.mkdir(parents=True)
        (other / "Other.dat").write_bytes(b"other")
        os.utime(other / "Other.dat", (631152000, 631152000))  # 1990: older than the archive, and a date ZIP holds
        self.assertEqual(zip_game.pack(other, str(self.out)), 1)
        with zipfile.ZipFile(self.out) as archive:
            self.assertEqual(archive.namelist(), ["Data/Other.dat"])

    def test_a_damaged_archive_is_packed_again(self):
        self.out.parent.mkdir()
        self.out.write_bytes(b"not a zip")
        self.assertEqual(zip_game.pack(self.data, str(self.out)), 2)

    def test_an_empty_folder_is_refused(self):
        empty = self.root / "Empty"
        empty.mkdir()
        with self.assertRaises(SystemExit):
            zip_game.pack(empty, str(self.out))


class WolfArchiveTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.dir.name)
        self.data = self.root / "Game" / "Data"
        (self.data / "BasicData").mkdir(parents=True)
        (self.data / "BasicData" / "Game.dat").write_bytes(b"game")
        (self.data / "SE.wolf").write_bytes(b"opaque")
        self.out = self.root / "out" / "game.zip"

    def tearDown(self):
        self.dir.cleanup()

    def names(self):
        with zipfile.ZipFile(self.out) as archive:
            return archive.namelist()

    def test_an_archive_is_packed_as_the_file_it_is(self):
        self.assertEqual(zip_game.pack(self.data, str(self.out)), 2)
        self.assertEqual(self.names(), ["Data/BasicData/Game.dat", "Data/SE.wolf"])
        with zipfile.ZipFile(self.out) as archive:
            self.assertEqual(archive.read("Data/SE.wolf"), b"opaque")
            self.assertEqual(archive.getinfo("Data/SE.wolf").compress_type, zipfile.ZIP_STORED)
            self.assertEqual(
                archive.getinfo("Data/BasicData/Game.dat").compress_type, zipfile.ZIP_DEFLATED
            )

    def test_the_extension_is_matched_ignoring_case(self):
        (self.data / "SE.wolf").rename(self.data / "BGM.WOLF")
        zip_game.pack(self.data, str(self.out))
        self.assertEqual(self.names(), ["Data/BGM.WOLF", "Data/BasicData/Game.dat"])
        with zipfile.ZipFile(self.out) as archive:
            self.assertEqual(archive.getinfo("Data/BGM.WOLF").compress_type, zipfile.ZIP_STORED)

    def test_a_folder_of_only_an_archive_is_packed(self):
        (self.data / "BasicData" / "Game.dat").unlink()
        self.assertEqual(zip_game.pack(self.data, str(self.out)), 1)
        self.assertEqual(self.names(), ["Data/SE.wolf"])

    def test_a_newer_archive_repacks(self):
        zip_game.pack(self.data, str(self.out))
        self.assertIsNone(zip_game.pack(self.data, str(self.out)))
        newer = os.path.getmtime(self.out) + 10
        os.utime(self.data / "SE.wolf", (newer, newer))
        self.assertEqual(zip_game.pack(self.data, str(self.out)), 2)

    def test_the_packer_opens_no_archive_and_runs_no_program(self):
        source = pathlib.Path(zip_game.__file__).read_text()
        self.assertNotIn("subprocess", source)
        self.assertNotIn("cargo", source)


if __name__ == "__main__":
    unittest.main()
