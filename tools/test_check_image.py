#!/usr/bin/env python3
"""
tools/test_check_image.py

Tests for tools/check_image.py, and the check itself on the repository's Dockerfile: the published
image must not be built from a stage that holds the Android SDK or NDK.
"""

import io
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import check_image as ci  # noqa: E402


def tar_bytes(files, mode="w"):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode=mode) as tar:
        for name, data in files:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return out.getvalue()


def check_image(layers):
    """check_archive of a saved image with these layers, each a list of file names."""
    members = [("manifest.json", b"[]")]
    for index, names in enumerate(layers):
        blob = tar_bytes([(name, b"x") for name in names], "w:gz" if index % 2 else "w")
        members.append((f"blobs/sha256/{index}", blob))
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "image.tar"
        path.write_bytes(tar_bytes(members))
        return ci.check_archive(path)


class DockerfileTest(unittest.TestCase):
    TEXT = (ci.ROOT / "Dockerfile").read_text(encoding="utf-8")

    def test_the_published_image_is_the_last_stage_and_reaches_no_sdk(self):
        self.assertEqual(ci.stages(self.TEXT)[-1][0], "pack")
        self.assertEqual(ci.check_stages(self.TEXT), [])

    def test_the_stages_that_hold_the_sdk_would_be_caught(self):
        for line in ("FROM dev AS pack\n", "COPY --from=android /opt/android /opt/android\n"):
            with self.subTest(line=line):
                self.assertTrue(ci.check_stages(self.TEXT + line))

    def test_the_workflow_publishes_the_default_stage(self):
        workflow = (ci.ROOT / ".github" / "workflows" / "docker.yml").read_text(encoding="utf-8")
        self.assertNotIn("target:", workflow)
        self.assertNotIn("--target dev", workflow)


class ArchiveTest(unittest.TestCase):
    def test_a_clean_image_passes(self):
        self.assertEqual(check_image([["usr/bin/python3"],
                                      ["workspace/crates/wolf-android/Cargo.toml",
                                       "usr/local/bin/wolf-desktop"]]), [])

    def test_a_file_of_the_sdk_or_ndk_in_any_layer_fails(self):
        for name in ("opt/android/licenses/x", "usr/lib/sdk/ndk/26/source.properties",
                     "sdk/platforms/android-34/android.jar", "x/build-tools/34.0.0/aapt2",
                     "x/bin/aarch64-linux-android26-clang", "opt/android/.wh..wh..opq"):
            with self.subTest(name=name):
                # A later layer that deletes it does not take it out of the image.
                self.assertTrue(check_image([["etc/os-release", name], ["opt/.wh.android"]]))

    def test_an_archive_without_layers_is_not_a_pass(self):
        self.assertTrue(check_image([]))


if __name__ == "__main__":
    unittest.main()
