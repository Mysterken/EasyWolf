#!/usr/bin/env python3
"""
tools/test_samples_cache.py

Tests for tools/samples_cache.py on made-up archives read through `file://` URLs: a miss, a hit,
a wrong key, a damaged entry, a changed pin and no key. Nothing here touches the network. The
tests that encrypt are skipped where there is no `openssl` command.
"""

import contextlib
import dataclasses
import hashlib
import io
import os
import shutil
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import samples_cache as sc  # noqa: E402
import setup_samples as ss  # noqa: E402
import test_setup_samples as made_up  # noqa: E402

KEY = "a key made up for this test"


@unittest.skipUnless(shutil.which("openssl"), "no openssl command")
class SamplesCacheTest(made_up.MadeUpSamples):
    def setUp(self):
        super().setUp()
        self.cache = self.base / "cache"
        self.samples = tuple(
            dataclasses.replace(sample, url=archive.as_uri())
            for sample, archive in ((self.ja, self.ja_zip), (self.en, self.en_zip))
        )
        self.asked: list[str] = []
        real = ss.download

        def counted(url, destination, delays=()):
            self.asked.append(url.rsplit("/", 1)[-1])
            real(url, destination, delays=())

        patch = mock.patch.object(ss, "download", counted)
        patch.start()
        self.addCleanup(patch.stop)

    def install(self, key: str = KEY, samples=None) -> tuple[int, bool, str]:
        """One run of the job on a fresh machine that restored `self.cache`: the exit status,
        whether the cache is to be saved, and everything printed."""
        self.asked.clear()
        self.cleanup_targets()
        output = self.base / "output"
        output.write_text("")
        environment = {sc.KEY_VARIABLE: key, "GITHUB_OUTPUT": str(output)}
        printed = io.StringIO()
        with (
            mock.patch.dict(os.environ, environment),
            contextlib.redirect_stdout(printed),
            contextlib.redirect_stderr(printed),
        ):
            code = sc.main(
                ["install", "--cache", str(self.cache), "--config", str(self.config),
                 "--targets", str(self.targets)],
                samples or self.samples,
            )
        return code, "save=true" in output.read_text(), printed.getvalue()

    def assert_installed(self) -> None:
        for role in ("sample_ja", "sample_en"):
            self.assertTrue((self.targets / "fixtures" / role / "Game.exe").is_file(), role)

    def entries(self) -> list[str]:
        return sorted(path.name for path in self.cache.iterdir())

    def test_a_miss_downloads_and_leaves_only_encrypted_files(self):
        code, save, printed = self.install()
        self.assertEqual((code, save), (0, True), printed)
        self.assertEqual(self.asked, ["ja.zip", "en.zip"])
        self.assertEqual(self.entries(), ["sample_en.zip.enc", "sample_ja.zip.enc"])
        encrypted = (self.cache / "sample_ja.zip.enc").read_bytes()
        self.assertNotIn(b"ja marker", encrypted)
        self.assertNotEqual(encrypted, self.ja_zip.read_bytes())
        self.assertNotIn(KEY, printed)
        self.assert_installed()

    def test_a_hit_asks_no_site_and_saves_nothing(self):
        self.install()
        code, save, printed = self.install()
        self.assertEqual((code, save, self.asked), (0, False, []), printed)
        self.assert_installed()

    def test_a_wrong_key_downloads_again_and_replaces_the_entry(self):
        self.install()
        code, save, printed = self.install(key="another key")
        self.assertEqual((code, save), (0, True), printed)
        self.assertEqual(self.asked, ["ja.zip", "en.zip"])
        self.assertIn("cannot be used", printed)
        code, save, printed = self.install(key="another key")
        self.assertEqual((code, save, self.asked), (0, False, []), printed)

    def test_a_damaged_entry_is_replaced_and_the_others_are_kept(self):
        self.install()
        entry = self.cache / "sample_ja.zip.enc"
        data = bytearray(entry.read_bytes())
        data[len(data) // 2] ^= 0xFF
        entry.write_bytes(bytes(data))
        code, save, printed = self.install()
        self.assertEqual((code, save, self.asked), (0, True, ["ja.zip"]), printed)
        self.assert_installed()

    def test_a_changed_pin_downloads_again_under_another_key(self):
        self.install()
        before = sc.key_prefix(self.samples)
        sha = made_up.make_zip(self.ja_zip, "Editor3/", b"ja marker", {"Editor3/new": b"1"})
        moved = (dataclasses.replace(self.samples[0], sha256=sha), self.samples[1])
        self.assertNotEqual(sc.key_prefix(moved), before)
        code, save, printed = self.install(samples=moved)
        self.assertEqual((code, save, self.asked), (0, True, ["ja.zip"]), printed)

    def test_without_a_key_it_downloads_and_writes_no_cache(self):
        code, save, printed = self.install(key="")
        self.assertEqual((code, save), (0, False), printed)
        self.assertEqual(self.asked, ["ja.zip", "en.zip"])
        self.assertFalse(self.cache.exists())
        self.assert_installed()

    def test_a_download_that_is_not_the_pin_is_never_saved(self):
        other = (dataclasses.replace(self.samples[0], sha256="0" * 64),)
        code, save, printed = self.install(samples=other)
        self.assertEqual((code, save), (1, False))
        self.assertIn("does not match the pinned", printed)
        self.assertEqual(self.entries(), [])

    def test_a_failed_download_keeps_its_exit_status(self):
        gone = (dataclasses.replace(self.samples[0], url=(self.base / "gone").as_uri()),)
        code, save, printed = self.install(samples=gone)
        self.assertEqual((code, save), (ss.EXIT_DOWNLOAD, False), printed)

    def test_nothing_else_stays_in_the_folder_that_is_saved(self):
        self.cache.mkdir()
        (self.cache / "stray.zip").write_bytes(b"plain")
        self.install()
        self.assertEqual(self.entries(), ["sample_en.zip.enc", "sample_ja.zip.enc"])

    def test_the_cache_key_names_the_format_and_the_pins(self):
        prefix = sc.key_prefix(ss.SAMPLES)
        pins = "".join(sample.sha256 for sample in ss.SAMPLES)
        self.assertEqual(
            prefix, f"samples-v{sc.FORMAT}-{hashlib.sha256(pins.encode()).hexdigest()[:16]}-"
        )


if __name__ == "__main__":
    unittest.main()
