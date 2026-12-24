#!/usr/bin/env python3
"""
tools/test_setup_samples.py

Tests for tools/setup_samples.py on made-up archives and a made-up `.targets` folder: the layout
discovery, the pin check, what is extracted, the freeze, idempotence, `--verify` and the offline
overrides. Nothing here touches the network: the download tests read a `file://` URL or ask a
server on this machine.
"""

import contextlib
import hashlib
import http.server
import io
import os
import shutil
import stat
import sys
import tempfile
import threading
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import setup_samples as ss  # noqa: E402

CONFIG = """
[live]
folders = ["sample_ja_raw", "sample_en_raw"]

[[role]]
name = "sample_ja"
source = "sample_ja_raw"
include = ["Data/**", "Game.exe", "Game.ini"]

[[role]]
name = "sample_en"
source = "sample_en_raw"
include = ["Data/**", "Game.exe", "Game.ini"]
"""


def make_zip(path: Path, root: str, marker: bytes, extra: dict[str, bytes] | None = None) -> str:
    """A release-shaped archive: the sample game below `root`, next to editor files that must not
    be extracted. Returns the archive's SHA-256."""
    entries = {
        f"{root}Data/BasicData/Game.dat": marker,
        f"{root}Data/MapData/TitleMap.mps": b"map",
        f"{root}Data/SE/beep.ogg": b"ogg",
        f"{root}Game.exe": b"MZ game",
        f"{root}Editor.exe": b"MZ editor",
        f"{root}Config.exe": b"MZ config",
        f"{root}manual.pdf": b"pdf",
        f"{root}Extras/assets.zip": b"zip",
    }
    entries.update(extra or {})
    with zipfile.ZipFile(path, "w", zipfile.ZIP_STORED) as bundle:
        for name, data in entries.items():
            bundle.writestr(name, data)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(*argv: str, samples: tuple[ss.Sample, ...]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = ss.main(list(argv), samples)
    return code, out.getvalue(), err.getvalue()


@contextlib.contextmanager
def server(answers):
    """A web server on this machine. It gives one answer per request, the last one again once
    they run out: (status, body) or (status, body, announced length). Yields the address and the
    list of the requests made."""
    asked: list[str] = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            status, body, *length = answers[min(len(asked), len(answers) - 1)]
            asked.append(self.path)
            self.send_response(status)
            self.send_header("Content-Length", str(length[0] if length else len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args):
            pass

    with http.server.HTTPServer(("127.0.0.1", 0), Handler) as web:
        thread = threading.Thread(target=web.serve_forever, kwargs={"poll_interval": 0.01})
        thread.start()
        try:
            yield f"http://127.0.0.1:{web.server_address[1]}/sample.zip", asked
        finally:
            web.shutdown()
            thread.join()


class MadeUpSamples(unittest.TestCase):
    """Two made-up sample archives and a `.targets` folder, without tests of its own."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.cleanup)
        self.base = Path(self.tmp.name)
        self.targets = self.base / ".targets"
        self.config = self.base / "fixtures.toml"
        self.config.write_text(CONFIG, encoding="utf-8")
        self.ja_zip = self.base / "ja.zip"
        self.en_zip = self.base / "en.zip"
        ja_sha = make_zip(self.ja_zip, "Editor3/", b"ja marker")
        en_sha = make_zip(self.en_zip, "en-US/", b"en marker")
        self.ja = ss.Sample(
            role="sample_ja",
            flag="ja",
            version="9.001",
            url="https://example.invalid/ja.zip",
            sha256=ja_sha,
            game_dat_sha256=hashlib.sha256(b"ja marker").hexdigest(),
        )
        self.en = ss.Sample(
            role="sample_en",
            flag="en",
            version="9.002",
            url="https://example.invalid/en.zip",
            sha256=en_sha,
            game_dat_sha256=hashlib.sha256(b"en marker").hexdigest(),
        )
        self.samples = (self.ja, self.en)

    def cleanup(self):
        # The frozen folders are read-only; give them back their write permission to delete.
        for folder, dirs, _files in os.walk(self.base):
            for name in dirs:
                path = Path(folder) / name
                if not path.is_symlink():
                    path.chmod(path.stat().st_mode | stat.S_IWUSR)
        self.tmp.cleanup()

    def cleanup_targets(self):
        """Removes what was installed, as on a machine that has nothing yet."""
        if self.targets.exists():
            ss.make_tree_writable(self.targets)
            shutil.rmtree(self.targets)

    def setup_args(self, *extra: str) -> list[str]:
        return [
            "--config", str(self.config),
            "--targets", str(self.targets),
            "--ja-zip", str(self.ja_zip),
            "--en-zip", str(self.en_zip),
            *extra,
        ]

    def install_both(self) -> None:
        code, out, err = run(*self.setup_args(), samples=self.samples)
        self.assertEqual(code, 0, err)

class SetupSamplesTest(MadeUpSamples):
    # --- the pins -----------------------------------------------------------------------------

    def test_pinned_releases_are_the_official_downloads(self):
        by_flag = {s.flag: s for s in ss.SAMPLES}
        self.assertEqual(
            by_flag["ja"].url,
            "https://www.silversecond.com/WolfRPGEditor/Data/WolfRPGEditor_3.736.zip",
        )
        self.assertEqual(
            by_flag["en"].url,
            "https://github.com/WoditorTrans2000/WoditorTranslationGallery/releases/download/"
            "v3.691/en-US-2.zip",
        )
        self.assertEqual(
            by_flag["v224"].url,
            "https://www.silversecond.com/WolfRPGEditor/Data/WolfRPGEditor_224.zip",
        )
        self.assertEqual({s.role for s in ss.SAMPLES}, {"sample_ja", "sample_en", "sample_v224"})
        for sample in ss.SAMPLES:
            self.assertRegex(sample.sha256, r"^[0-9a-f]{64}$")
            self.assertRegex(sample.game_dat_sha256, r"^[0-9a-f]{64}$")

    # --- layout and extraction ----------------------------------------------------------------

    def test_game_root_is_found_whatever_the_top_folder_is(self):
        for root in ("", "WOLF_RPG_Editor3/", "en-US/", "deep/er/"):
            names = [f"{root}Data/BasicData/Game.dat", f"{root}Game.exe"]
            self.assertEqual(ss.game_root(names), root)

    def test_game_root_without_a_sample_game_is_an_error(self):
        with self.assertRaises(ss.SetupError):
            ss.game_root(["Editor.exe", "Data/other.dat"])

    def test_game_root_with_two_sample_games_is_an_error(self):
        with self.assertRaises(ss.SetupError):
            ss.game_root(["a/Data/BasicData/Game.dat", "b/Data/BasicData/Game.dat"])

    def test_extract_keeps_the_data_and_the_executable_only(self):
        raw = self.base / "raw"
        count = ss.extract_sample(self.ja_zip, raw)
        files = {p.relative_to(raw).as_posix() for p in raw.rglob("*") if p.is_file()}
        self.assertEqual(
            files,
            {"Data/BasicData/Game.dat", "Data/MapData/TitleMap.mps", "Data/SE/beep.ogg", "Game.exe"},
        )
        self.assertEqual(count, 4)

    def test_extract_replaces_what_was_there(self):
        raw = self.base / "raw"
        raw.mkdir()
        (raw / "stale.txt").write_text("old")
        ss.extract_sample(self.ja_zip, raw)
        self.assertFalse((raw / "stale.txt").exists())

    def test_extract_refuses_an_entry_that_leaves_the_target(self):
        evil = self.base / "evil.zip"
        make_zip(evil, "g/", b"m", {"g/Data/../../../escape.txt": b"x"})
        with self.assertRaises(ss.SetupError):
            ss.extract_sample(evil, self.base / "raw")
        self.assertFalse((self.base / "escape.txt").exists())

    # --- the pin check ------------------------------------------------------------------------

    def test_a_changed_archive_stops_with_the_two_checksums(self):
        other = self.base / "other.zip"
        make_zip(other, "Editor3/", b"another version")
        with self.assertRaises(ss.SetupError) as caught:
            ss.check_archive(self.ja, other)
        message = str(caught.exception)
        self.assertIn(self.ja.sha256, message)
        self.assertIn(hashlib.sha256(other.read_bytes()).hexdigest(), message)
        self.assertIn("9.001", message)

    def test_main_reports_a_mismatching_archive_and_changes_nothing(self):
        other = self.base / "other.zip"
        make_zip(other, "Editor3/", b"another version")
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets),
            "--ja-only", "--ja-zip", str(other),
            samples=self.samples,
        )
        self.assertEqual(code, 1)
        self.assertIn("does not match the pinned 9.001", err)
        self.assertFalse((self.targets / "fixtures" / "sample_ja").exists())

    def test_a_missing_archive_is_reported(self):
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets),
            "--ja-only", "--ja-zip", str(self.base / "nope.zip"),
            samples=self.samples,
        )
        self.assertEqual(code, 1)
        self.assertIn("is not a file", err)

    def test_a_file_that_is_not_a_zip_is_reported(self):
        junk = self.base / "junk.zip"
        junk.write_bytes(b"not a zip")
        sample = ss.Sample(
            "sample_ja", "ja", "9.001", "https://example.invalid/x",
            hashlib.sha256(b"not a zip").hexdigest(), self.ja.game_dat_sha256,
        )
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets),
            "--ja-only", "--ja-zip", str(junk),
            samples=(sample, self.en),
        )
        self.assertEqual(code, 1)
        self.assertIn("not a zip archive", err)

    # --- install, freeze, verify --------------------------------------------------------------

    def test_install_freezes_both_samples_read_only_with_a_manifest(self):
        self.install_both()
        fixtures = self.targets / "fixtures"
        for role, marker in (("sample_ja", b"ja marker"), ("sample_en", b"en marker")):
            game_dat = fixtures / role / "Data" / "BasicData" / "Game.dat"
            self.assertEqual(game_dat.read_bytes(), marker)
            self.assertFalse(os.access(game_dat, os.W_OK))
            if os.name != "nt":  # os.access ignores the read-only flag of a folder on Windows
                self.assertFalse(os.access(fixtures / role, os.W_OK))
            self.assertFalse((fixtures / role / "Editor.exe").exists())
        manifest = (fixtures / "MANIFEST.sha256").read_text()
        self.assertIn("sample_ja/Data/BasicData/Game.dat", manifest)
        self.assertIn("sample_en/Game.exe", manifest)
        self.assertTrue((fixtures / "MANIFEST.stat").is_file())

    def test_verify_passes_after_an_install_and_fails_before_it(self):
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--verify",
            samples=self.samples,
        )
        self.assertEqual(code, 1)
        self.assertIn("not installed", err)
        self.install_both()
        code, out, _err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--verify",
            samples=self.samples,
        )
        self.assertEqual(code, 0)
        self.assertIn("frozen as pinned", out)

    def test_verify_notices_a_changed_file(self):
        self.install_both()
        target = self.targets / "fixtures" / "sample_en" / "Data" / "SE" / "beep.ogg"
        target.chmod(0o644)
        target.write_bytes(b"tampered")
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--verify",
            samples=self.samples,
        )
        self.assertEqual(code, 1)
        self.assertIn("changed sample_en/Data/SE/beep.ogg", err)

    def test_verify_notices_a_file_the_manifest_does_not_list(self):
        self.install_both()
        folder = self.targets / "fixtures" / "sample_ja" / "Data"
        folder.chmod(0o755)
        (folder / "extra.dat").write_bytes(b"x")
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--verify",
            "--ja-only", samples=self.samples,
        )
        self.assertEqual(code, 1)
        self.assertIn("not in the manifest", err)

    def test_verify_notices_another_version_of_the_sample(self):
        self.install_both()
        moved = ss.Sample(
            "sample_ja", "ja", "9.003", self.ja.url, self.ja.sha256,
            hashlib.sha256(b"newer marker").hexdigest(),
        )
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--verify",
            "--ja-only", samples=(moved, self.en),
        )
        self.assertEqual(code, 1)
        self.assertIn("another version", err)

    def test_a_second_run_changes_nothing(self):
        self.install_both()
        stats = (self.targets / "fixtures" / "MANIFEST.stat").read_text()
        code, out, _err = run(*self.setup_args(), samples=self.samples)
        self.assertEqual(code, 0)
        self.assertEqual(out.count("already installed"), 2)
        self.assertEqual((self.targets / "fixtures" / "MANIFEST.stat").read_text(), stats)

    def test_force_installs_again(self):
        self.install_both()
        code, out, _err = run(*self.setup_args("--force"), samples=self.samples)
        self.assertEqual(code, 0)
        self.assertNotIn("already installed", out)
        self.assertIn("extracted and frozen read-only", out)
        code, _out, _err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--verify",
            samples=self.samples,
        )
        self.assertEqual(code, 0)

    def test_force_repairs_a_changed_sample(self):
        self.install_both()
        target = self.targets / "fixtures" / "sample_ja" / "Game.exe"
        target.chmod(0o644)
        target.write_bytes(b"tampered")
        code, _out, _err = run(*self.setup_args(), samples=self.samples)  # changed: reinstalled
        self.assertEqual(code, 0)
        self.assertEqual(target.read_bytes(), b"MZ game")

    def test_only_one_sample_is_installed_with_its_flag(self):
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets),
            "--en-only", "--en-zip", str(self.en_zip),
            samples=self.samples,
        )
        self.assertEqual(code, 0, err)
        self.assertTrue((self.targets / "fixtures" / "sample_en").is_dir())
        self.assertFalse((self.targets / "fixtures" / "sample_ja").exists())

    def test_a_zip_for_the_excluded_sample_is_a_usage_error(self):
        with self.assertRaises(SystemExit) as caught, contextlib.redirect_stderr(io.StringIO()):
            ss.main(
                ["--ja-only", "--en-zip", str(self.en_zip), "--targets", str(self.targets)],
                self.samples,
            )
        self.assertEqual(caught.exception.code, 2)

    def test_the_other_roles_of_the_manifest_are_left_alone(self):
        fixtures = self.targets / "fixtures"
        fixtures.mkdir(parents=True)
        (fixtures / "MANIFEST.sha256").write_text("0" * 64 + "  other_role/x.dat\n")
        (fixtures / "MANIFEST.stat").write_text("1 2 other_role/x.dat\n")
        self.install_both()
        self.assertIn("other_role/x.dat", (fixtures / "MANIFEST.sha256").read_text())
        self.assertIn("other_role/x.dat", (fixtures / "MANIFEST.stat").read_text())

    def test_a_role_missing_from_the_config_is_reported(self):
        self.config.write_text(CONFIG.replace("sample_en", "sample_xx"), encoding="utf-8")
        code, _out, err = run(
            "--config", str(self.config), "--targets", str(self.targets),
            "--en-only", "--en-zip", str(self.en_zip),
            samples=self.samples,
        )
        self.assertEqual(code, 1)
        self.assertIn("no role 'sample_en'", err)

    # --- the download (a file:// URL stands in for the network) -------------------------------

    def test_download_writes_the_archive_through_a_part_file(self):
        destination = self.base / "got.zip"
        ss.download(self.ja_zip.as_uri(), destination)
        self.assertEqual(destination.read_bytes(), self.ja_zip.read_bytes())
        self.assertFalse(destination.with_name("got.zip.part").exists())

    def test_download_failure_names_the_offline_override(self):
        with self.assertRaises(ss.SetupError) as caught:
            ss.download((self.base / "missing.zip").as_uri(), self.base / "got.zip", delays=())
        self.assertIn("--ja-zip", str(caught.exception))
        self.assertFalse((self.base / "got.zip").exists())
        self.assertFalse((self.base / "got.zip.part").exists())

    def test_install_without_an_override_downloads_and_checks_the_pin(self):
        local = ss.Sample(
            "sample_ja", "ja", "9.001", self.ja_zip.as_uri(), self.ja.sha256, self.ja.game_dat_sha256
        )
        code, out, err = run(
            "--config", str(self.config), "--targets", str(self.targets), "--ja-only",
            samples=(local, self.en),
        )
        self.assertEqual(code, 0, err)
        self.assertIn("downloading", out)
        self.assertTrue((self.targets / "fixtures" / "sample_ja" / "Game.exe").is_file())

    # --- a failed download, against a server on this machine ----------------------------------
    def test_a_server_that_refuses_for_a_moment_is_asked_again(self):
        with server([(503, b""), (200, b"archive")]) as (url, asked):
            destination = self.base / "got.zip"
            ss.download(url, destination, delays=(0, 0))
        self.assertEqual(destination.read_bytes(), b"archive")
        self.assertEqual(len(asked), 2)

    def test_the_retries_are_few(self):
        with server([(503, b"")]) as (url, asked), self.assertRaises(ss.DownloadError):
            ss.download(url, self.base / "got.zip", delays=(0, 0))
        self.assertEqual(len(asked), 3)

    def test_a_refusal_that_will_not_change_is_not_retried(self):
        with server([(404, b"")]) as (url, asked), self.assertRaises(ss.DownloadError):
            ss.download(url, self.base / "got.zip", delays=(0, 0))
        self.assertEqual(len(asked), 1)

    def test_a_download_cut_short_is_a_download_failure(self):
        with server([(200, b"half", 100)]) as (url, _), self.assertRaises(ss.DownloadError):
            ss.download(url, self.base / "got.zip", delays=())
        self.assertFalse((self.base / "got.zip").exists())
        self.assertFalse((self.base / "got.zip.part").exists())

    def test_a_failed_download_has_its_own_exit_status(self):
        with server([(404, b"")]) as (url, _):
            gone = ss.Sample("sample_ja", "ja", "9.001", url, "0" * 64, "0" * 64)
            code, _out, err = run(
                "--config", str(self.config), "--targets", str(self.targets), "--ja-only",
                samples=(gone,),
            )
        self.assertEqual(code, ss.EXIT_DOWNLOAD)
        self.assertIn("cannot download", err)

    def test_an_archive_that_is_not_the_pin_is_not_a_download_failure(self):
        with server([(200, b"another release")]) as (url, _):
            other = ss.Sample("sample_ja", "ja", "9.001", url, "0" * 64, "0" * 64)
            code, _out, err = run(
                "--config", str(self.config), "--targets", str(self.targets), "--ja-only",
                samples=(other,),
            )
        self.assertEqual(code, 1)
        self.assertIn("does not match the pinned", err)


if __name__ == "__main__":
    unittest.main()
