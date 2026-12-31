#!/usr/bin/env python3
"""
tools/setup_samples.py

One-shot setup of the Tier 2 test data: the official WOLF RPG Editor sample games.

    sample_ja   WOLF RPG Editor 3.736, the official Japanese distribution
    sample_en   WOLF RPG Editor 3.691, the official English translation (en-US-2.zip)

Nothing of either game is in the repository (LEGAL.md) and `cargo test` / `cargo build` never
download anything: this script is the only place that does. It runs when a developer asks for it
(`just setup-samples`) and in one CI job (.github/workflows/samples.yml), through
tools/samples_cache.py, which downloads from the same URLs and keeps only encrypted copies of the
archives for later runs of that job. It

  1. takes the release archive from `--ja-zip` / `--en-zip` / `--v224-zip` (a copy fetched by hand) or downloads
     it from the pinned URL,
  2. checks the archive against the pinned SHA-256 (an upstream re-release or a version bump
     stops here with a message that says so, instead of failing a test somewhere below),
  3. extracts only `Data/` and `Game.exe` of the sample game, with no editor binary, into
     `.targets/sample_ja_raw/` or `.targets/sample_en_raw/`,
  4. freezes the copy read-only into `.targets/fixtures/sample_ja/` and `sample_en/`
     (tools/freeze_fixtures.py, roles of tools/fixtures.toml), which is what the tests read.

    python3 tools/setup_samples.py                 install the samples that are not frozen yet
    python3 tools/setup_samples.py --ja-only       or --en-only, --v224-only
    python3 tools/setup_samples.py --ja-zip PATH   use a local archive instead of the download
    python3 tools/setup_samples.py --force         fetch, extract and freeze again
    python3 tools/setup_samples.py --verify        check the frozen samples, change nothing

A download that fails is tried twice more, after 15 and 60 seconds (not when the site answers
that the file is not there or refuses the request).

Exit status: 0 done, 1 a sample is missing, changed or does not match its pin, 2 usage error,
3 a download failed.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import shutil
import stat
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import freeze_fixtures as ff  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
CHUNK = 1 << 20
GAME_DAT = "Data/BasicData/Game.dat"
# What of a sample game's folder the tests read: its data and its executable. The editor,
# its configuration tool, the manuals and the asset collections of the archive stay out.
KEEP = ("Data/", "Game.exe", "Game.ini")
USER_AGENT = "easywolf-setup-samples"
TIMEOUT_SECONDS = 60
# The waits before the second and third try of a download.
RETRY_DELAYS = (15.0, 60.0)
# The exit status of a download that failed, so that a caller can tell it from anything else.
EXIT_DOWNLOAD = 3


@dataclass(frozen=True)
class Sample:
    role: str  # the fixture role (tools/fixtures.toml) and the name of the frozen folder
    flag: str  # `ja`, `en` or `v224`, the stem of --ja-only / --ja-zip
    version: str
    url: str
    sha256: str  # of the whole archive
    game_dat_sha256: str  # of Data/BasicData/Game.dat inside it: names the sample's version
    # The sample game's folder, for an archive that holds more data folders than the sample's.
    root: str | None = None

    @property
    def raw(self) -> str:
        return f"{self.role}_raw"


SAMPLES = (
    Sample(
        role="sample_ja",
        flag="ja",
        version="3.736",
        url="https://www.silversecond.com/WolfRPGEditor/Data/WolfRPGEditor_3.736.zip",
        sha256="460af9c154130792bf6cc5bb0d1e728c91ba6e70c831c5ffe65bebe96418e369",
        game_dat_sha256="04340e3f1077cba16e6b745ed96c143e0a6a6c5760836c5ebbea12a2ea5acc5d",
    ),
    Sample(
        role="sample_en",
        flag="en",
        version="3.691",
        url=(
            "https://github.com/WoditorTrans2000/WoditorTranslationGallery/releases/"
            "download/v3.691/en-US-2.zip"
        ),
        sha256="8de8969c1fe17107d7abee0251abe38d7d7b8acaf6594ff7dffd5c26544df37b",
        game_dat_sha256="9037d1a0f59c8d13f0f52ca9f1bfd5d1423a4fd61844861a248bada640872bd4",
    ),
    # The last 2.x line with files in Shift-JIS: the parser tests read it as written by that editor.
    Sample(
        role="sample_v224",
        flag="v224",
        version="2.24",
        url="https://www.silversecond.com/WolfRPGEditor/Data/WolfRPGEditor_224.zip",
        sha256="d43a3e252ff1e7feb530069634e83989a80ffa13c076726e87ea4083d2d36eef",
        game_dat_sha256="8dc06e0597e6f37e5eb028e0846548608b2d9945b5123965d1efd3c83b96fa5a",
        root="WOLF_RPG_Editor2/",
    ),
)


class SetupError(Exception):
    """A problem to report on stderr as `setup_samples: <message>` (exit status 1)."""


class DownloadError(SetupError):
    """The publisher's site did not give the archive (exit status EXIT_DOWNLOAD)."""


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while block := handle.read(CHUNK):
            digest.update(block)
    return digest.hexdigest()


def download(url: str, destination: Path, delays: tuple[float, ...] | None = None) -> None:
    """Fetches `url` into `destination` through a temporary file, so a failed download leaves
    nothing that looks like an archive. A failure that may pass is tried again after each of
    `delays` seconds (RETRY_DELAYS); raises DownloadError when none of the tries gave the file."""
    delays = RETRY_DELAYS if delays is None else delays
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    temporary = destination.with_name(destination.name + ".part")
    for attempt in range(len(delays) + 1):
        try:
            with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
                announced = response.headers.get("Content-Length")
                with temporary.open("wb") as out:
                    shutil.copyfileobj(response, out, CHUNK)
            # A connection closed early ends the copy without an error.
            received = temporary.stat().st_size
            if announced is not None and received < int(announced):
                raise OSError(f"the connection closed after {received} of {announced} bytes")
            temporary.replace(destination)
            return
        except (OSError, http.client.HTTPException) as error:  # URLError is an OSError
            temporary.unlink(missing_ok=True)
            # A site that says the file is not there, or not for us, is not asked again.
            final = (
                isinstance(error, urllib.error.HTTPError)
                and 400 <= error.code < 500
                and error.code not in (408, 429)
            )
            if final or attempt == len(delays):
                raise DownloadError(
                    f"cannot download {url}: {error}\n"
                    "  fetch the archive with a browser and pass it with "
                    "--ja-zip PATH / --en-zip PATH / --v224-zip PATH"
                ) from error
            print(
                f"setup_samples: cannot download {url}: {error}; "
                f"next try in {delays[attempt]:g} s",
                file=sys.stderr,
            )
            time.sleep(delays[attempt])


def check_archive(sample: Sample, archive: Path) -> None:
    """Fails with an explanation when `archive` is not the release the tests are pinned to."""
    if not archive.is_file():
        raise SetupError(f"{sample.role}: {archive} is not a file")
    digest = sha256_of(archive)
    if digest != sample.sha256:
        raise SetupError(
            f"{sample.role}: {archive.name} does not match the pinned {sample.version} release\n"
            f"  expected sha256 {sample.sha256}\n"
            f"  found    sha256 {digest}\n"
            "  the upstream archive was re-released or is another version; the tests read exactly\n"
            f"  the pinned {sample.version} data. To move to the new release, install it with\n"
            "  its checksum in SAMPLES (tools/setup_samples.py) and re-check the assertions that\n"
            "  name maps, files and ticks of the sample."
        )


def game_root(names: list[str]) -> str:
    """The folder of the archive that holds the sample game (`Data/BasicData/Game.dat`), with a
    trailing slash, or "" at the top level. The name of that folder differs between the
    releases (`WOLF_RPG_Editor3/`, `en-US/`), so it is found, not assumed."""
    roots = sorted(
        {name[: -len(GAME_DAT)] for name in names if name.endswith("/" + GAME_DAT) or name == GAME_DAT}
    )
    if not roots:
        raise SetupError(f"no sample game ({GAME_DAT}) in the archive")
    if len(roots) > 1:
        raise SetupError(f"several sample games in the archive: {', '.join(roots)}")
    return roots[0]


def extract_sample(archive: Path, destination: Path, root: str | None = None) -> int:
    """Replaces `destination` with `Data/**`, `Game.exe` and `Game.ini` of the archive's sample
    game. Returns the number of files written. An entry that would leave `destination` is
    refused."""
    with zipfile.ZipFile(archive) as bundle:
        names = bundle.namelist()
        prefix = game_root(names) if root is None else root
        wanted = [
            name
            for name in names
            if not name.endswith("/")
            and name.startswith(prefix)
            and name[len(prefix) :].startswith(KEEP)
        ]
        if destination.exists():
            make_tree_writable(destination)
            shutil.rmtree(destination)
        destination.mkdir(parents=True)
        base = destination.resolve()
        for name in wanted:
            target = (base / name[len(prefix) :]).resolve()
            if base != target and base not in target.parents:
                raise SetupError(f"{archive.name}: the entry {name!r} leaves the target folder")
            target.parent.mkdir(parents=True, exist_ok=True)
            with bundle.open(name) as source, target.open("wb") as out:
                shutil.copyfileobj(source, out, CHUNK)
    return len(wanted)


def make_tree_writable(tree: Path) -> None:
    for path in [tree, *tree.rglob("*")]:
        if not path.is_symlink():
            path.chmod(path.stat().st_mode | stat.S_IWUSR)


def role_named(roles: list[ff.Role], name: str) -> ff.Role:
    for role in roles:
        if role.name == name:
            return role
    raise SetupError(f"{ff.CONFIG.name} has no role {name!r}")


def frozen_status(targets: Path, sample: Sample) -> str | None:
    """None when the sample is frozen as pinned, else what is wrong with it. Hashes the files
    of this sample only (the manifest lists the other roles of the machine as well)."""
    fixtures = targets / ff.FIXTURES_NAME
    hashes = ff.read_manifest(fixtures)
    prefix = sample.role + "/"
    mine = {path: digest for path, digest in hashes.items() if path.startswith(prefix)}
    if not mine:
        return f"{sample.role}: not installed"
    marker = hashes.get(prefix + GAME_DAT)
    if marker != sample.game_dat_sha256:
        return (
            f"{sample.role}: frozen, but {GAME_DAT} is not the pinned {sample.version} one "
            "(another version of the sample)"
        )
    for path in sorted(mine):
        full = fixtures / path
        if not full.is_file():
            return f"{sample.role}: missing {path}"
        if ff.sha256_of(full) != mine[path]:
            return f"{sample.role}: changed {path}"
    on_disk = {
        p.relative_to(fixtures).as_posix() for p in (fixtures / sample.role).rglob("*") if p.is_file()
    }
    extra = sorted(on_disk - set(mine))
    if extra:
        return f"{sample.role}: not in the manifest: {extra[0]}"
    return None


def install(
    sample: Sample,
    targets: Path,
    roles: list[ff.Role],
    archive: Path | None,
    force: bool,
) -> None:
    """Installs one sample: the archive (given, or downloaded), the pin check, the extraction and
    the freeze. A sample that is frozen as pinned is left alone without `force`."""
    problem = frozen_status(targets, sample)
    if problem is None and not force:
        print(f"{sample.role:12} {sample.version}: already installed")
        return
    role = role_named(roles, sample.role)
    with tempfile.TemporaryDirectory(prefix="easywolf-sample-") as scratch:
        if archive is None:
            archive = Path(scratch) / f"{sample.role}.zip"
            print(f"{sample.role:12} {sample.version}: downloading {sample.url}")
            download(sample.url, archive)
        check_archive(sample, archive)
        raw = targets / sample.raw
        try:
            count = extract_sample(archive, raw, sample.root)
        except zipfile.BadZipFile as error:
            raise SetupError(f"{sample.role}: {archive} is not a zip archive: {error}") from error
    marker = raw / GAME_DAT
    if not marker.is_file() or sha256_of(marker) != sample.game_dat_sha256:
        raise SetupError(
            f"{sample.role}: the archive matches its pin but {GAME_DAT} is not the pinned one"
        )
    status = ff.freeze(targets, [role], refresh=True, only=[sample.role])
    if status != 0:
        raise SetupError(f"{sample.role}: freezing failed")
    print(f"{sample.role:12} {sample.version}: {count} files extracted and frozen read-only")


def verify(targets: Path, samples: list[Sample]) -> int:
    status = 0
    for sample in samples:
        problem = frozen_status(targets, sample)
        if problem:
            print(f"setup_samples: {problem}", file=sys.stderr)
            status = 1
        else:
            print(f"{sample.role:12} {sample.version}: frozen as pinned")
    if status:
        print("setup_samples: run `just setup-samples` (or with --force) to install them",
              file=sys.stderr)
    return status


def main(argv: list[str] | None = None, samples: tuple[Sample, ...] = SAMPLES) -> int:
    parser = argparse.ArgumentParser(
        description="Install the official sample games the Tier 2 tests read."
    )
    only = parser.add_mutually_exclusive_group()
    only.add_argument("--ja-only", action="store_true", help="only the Japanese sample")
    only.add_argument("--en-only", action="store_true", help="only the English sample")
    only.add_argument("--v224-only", action="store_true", help="only the 2.24 sample")
    parser.add_argument("--ja-zip", type=Path, metavar="PATH", help="a local 3.736 archive")
    parser.add_argument("--en-zip", type=Path, metavar="PATH", help="a local 3.691 archive")
    parser.add_argument("--v224-zip", type=Path, metavar="PATH", help="a local 2.24 archive")
    parser.add_argument("--verify", action="store_true", help="check the frozen samples only")
    parser.add_argument("--force", action="store_true", help="fetch, extract and freeze again")
    parser.add_argument("--config", type=Path, default=ff.CONFIG)
    parser.add_argument("--targets", type=Path, default=ROOT / ".targets")
    args = parser.parse_args(argv)

    only = {"ja": args.ja_only, "en": args.en_only, "v224": args.v224_only}
    local = {"ja": args.ja_zip, "en": args.en_zip, "v224": args.v224_zip}
    wanted = [flag for flag, chosen_only in only.items() if chosen_only]
    chosen = [s for s in samples if not wanted or s.flag in wanted]
    for flag, archive in local.items():
        if archive and not any(s.flag == flag for s in chosen):
            parser.error(f"--{flag}-zip with --{wanted[0]}-only")
    if args.verify:
        return verify(args.targets, chosen)
    try:
        roles, _live = ff.load_config(args.config)
        args.targets.mkdir(exist_ok=True)
        for sample in chosen:
            install(sample, args.targets, roles, local[sample.flag], args.force)
    except DownloadError as error:
        print(f"setup_samples: {error}", file=sys.stderr)
        return EXIT_DOWNLOAD
    except (SetupError, OSError, ValueError, KeyError) as error:
        print(f"setup_samples: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
