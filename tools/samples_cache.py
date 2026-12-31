#!/usr/bin/env python3
"""
tools/samples_cache.py

The sample games of the CI job (.github/workflows/samples.yml): installs them from encrypted
copies of the three official archives that an earlier run left in the Actions cache, and
downloads from the publishers only what those copies do not give. Contributors use
`just setup-samples`, which keeps no archive.

Whoever opens a pull request can read the caches of master, so nothing is ever written to the
cache folder but archives encrypted with the secret SAMPLES_CACHE_KEY. The plaintext lives in a
temporary folder outside the checkout for the length of the run.

The cipher is `openssl enc -aes-256-cbc -pbkdf2` with 600000 iterations: openssl is on the
runner image and reads the key from the environment. `enc` authenticates nothing, and need not
here: every archive, decrypted or downloaded, must have the SHA-256 pinned in setup_samples.py
before it is used, so a damaged or swapped copy is only a reason to download again.

    python3 tools/samples_cache.py key                  the prefix of the Actions cache key
    python3 tools/samples_cache.py install --cache DIR  install the samples, fill DIR

Without SAMPLES_CACHE_KEY `install` downloads and writes nothing to DIR. When DIR got a new
encrypted copy it appends `save=true` to the file GITHUB_OUTPUT names.

Exit status: that of tools/setup_samples.py (3: a download failed).
"""

from __future__ import annotations

import argparse
import hashlib
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import setup_samples as ss  # noqa: E402

KEY_VARIABLE = "SAMPLES_CACHE_KEY"
# Raise it when the way the files are encrypted or laid out changes: older entries are left.
FORMAT = 1
CIPHER = ["-aes-256-cbc", "-pbkdf2", "-iter", "600000", "-md", "sha256"]


def key_prefix(samples: tuple[ss.Sample, ...]) -> str:
    """The cache key up to the part a run adds: the format and the pinned checksums."""
    pins = "".join(sample.sha256 for sample in samples)
    return f"samples-v{FORMAT}-{hashlib.sha256(pins.encode()).hexdigest()[:16]}-"


def openssl(source: Path, destination: Path, *extra: str) -> bool:
    """Encrypts (or with `-d` decrypts) `source` into `destination`. The key is read by openssl
    from the environment: it is on no command line."""
    command = ["openssl", "enc", *extra, *CIPHER, "-pass", f"env:{KEY_VARIABLE}",
               "-in", str(source), "-out", str(destination)]
    return subprocess.run(command, capture_output=True, check=False).returncode == 0


def cached(sample: ss.Sample, entry: Path, archive: Path) -> bool:
    """True when the encrypted `entry` gave the pinned archive, written to `archive`."""
    if not entry.is_file():
        print(f"{sample.role:12} {sample.version}: no cached copy")
        return False
    if openssl(entry, archive, "-d") and ss.sha256_of(archive) == sample.sha256:
        print(f"{sample.role:12} {sample.version}: from the cached copy")
        return True
    print(f"{sample.role:12} {sample.version}: the cached copy cannot be used "
          "(it does not decrypt into the pinned archive)")
    return False


def fetch(samples: tuple[ss.Sample, ...], cache: Path, scratch: Path) -> tuple[list[str], bool]:
    """Puts every archive into `scratch`, and an encrypted copy of each downloaded one into
    `cache`. Returns the setup_samples arguments that name them and whether `cache` changed."""
    arguments: list[str] = []
    changed = False
    cache.mkdir(parents=True, exist_ok=True)
    # The whole folder is saved: nothing but the encrypted copies of these samples may be in it.
    names = {f"{sample.role}.zip.enc" for sample in samples}
    for path in cache.iterdir():
        if path.name not in names:
            path.unlink()
    for sample in samples:
        entry = cache / f"{sample.role}.zip.enc"
        archive = scratch / f"{sample.role}.zip"
        if not cached(sample, entry, archive):
            print(f"{sample.role:12} {sample.version}: downloading {sample.url}")
            ss.download(sample.url, archive)
            ss.check_archive(sample, archive)
            if not openssl(archive, entry):
                entry.unlink(missing_ok=True)
                raise ss.SetupError(f"{sample.role}: openssl could not encrypt the archive")
            changed = True
        arguments += [f"--{sample.flag}-zip", str(archive)]
    return arguments, changed


def install(cache: Path, extra: list[str], samples: tuple[ss.Sample, ...]) -> int:
    if not os.environ.get(KEY_VARIABLE):
        print(f"{KEY_VARIABLE} is not set: downloading, and nothing is cached")
        return ss.main(extra, samples)
    with tempfile.TemporaryDirectory(prefix="easywolf-sample-archives-") as scratch:
        try:
            arguments, changed = fetch(samples, cache, Path(scratch))
        except ss.DownloadError as error:
            print(f"samples_cache: {error}", file=sys.stderr)
            return ss.EXIT_DOWNLOAD
        except (ss.SetupError, OSError) as error:
            print(f"samples_cache: {error}", file=sys.stderr)
            return 1
        status = ss.main([*arguments, *extra], samples)
    output = os.environ.get("GITHUB_OUTPUT")
    if status == 0 and changed and output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write("save=true\n")
    return status


def main(argv: list[str] | None = None, samples: tuple[ss.Sample, ...] = ss.SAMPLES) -> int:
    parser = argparse.ArgumentParser(description="The sample games of the CI job.")
    parser.add_argument("command", choices=["key", "install"])
    parser.add_argument("--cache", type=Path, help="the folder of the encrypted copies")
    parser.add_argument("--config", help="passed to setup_samples.py")
    parser.add_argument("--targets", help="passed to setup_samples.py")
    args = parser.parse_args(argv)
    if args.command == "key":
        print(key_prefix(samples))
        return 0
    if args.cache is None:
        parser.error("install needs --cache")
    extra = []
    for name, value in (("--config", args.config), ("--targets", args.targets)):
        if value:
            extra += [name, value]
    return install(args.cache, extra, samples)


if __name__ == "__main__":
    sys.exit(main())
