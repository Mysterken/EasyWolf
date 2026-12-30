"""Tests of tools/check_release.py and of what release.yml relies on."""

import contextlib
import io
import os
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_release  # noqa: E402

RELEASE_YML = (check_release.ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")


def jobs(workflow: str) -> dict[str, str]:
    """The text of each job of a workflow, by id."""
    body = workflow.split("\njobs:\n", 1)[1]
    parts = re.split(r"(?m)^  ([\w-]+):\n", body)
    return dict(zip(parts[1::2], parts[2::2]))


class Files(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.expected = check_release.expected_files()
        for name in self.expected:
            (self.directory / name).write_bytes(b"x")

    def errors(self):
        return check_release.file_errors(self.directory, self.expected)

    def test_a_complete_release_passes(self):
        self.assertEqual(self.errors(), [])

    def test_a_missing_file_fails(self):
        (self.directory / "easywolf-windows-x86.zip").unlink()
        self.assertEqual(self.errors(), ["missing: easywolf-windows-x86.zip"])

    def test_an_empty_file_fails(self):
        (self.directory / "easywolf-android.apk").write_bytes(b"")
        self.assertEqual(self.errors(), ["empty or not a file: easywolf-android.apk"])

    def test_an_unlisted_file_fails(self):
        (self.directory / "easywolf.apk.idsig").write_bytes(b"x")
        self.assertEqual(self.errors(), ["not in release-files.txt: easywolf.apk.idsig"])

    def test_no_name_is_listed_twice(self):
        self.assertEqual(len(self.expected), len(set(self.expected)))


class Version(unittest.TestCase):
    def errors(self, tag, version="0.1.1"):
        return check_release.version_errors(tag, dict.fromkeys(check_release.PROGRAM_CRATES, version))

    def test_the_version_of_the_crates_is_accepted(self):
        self.assertEqual(self.errors("v0.1.1"), [])

    def test_a_wrong_tag_fails_and_says_what_to_change(self):
        (error,) = self.errors("v0.1.2")
        for part in ("v0.1.2", "0.1.1", "wolf-android", "wolf-desktop", "[workspace.package]"):
            self.assertIn(part, error)

    def test_one_crate_left_behind_fails(self):
        versions = dict.fromkeys(check_release.PROGRAM_CRATES, "0.1.1") | {"wolf-web": "0.1.0"}
        self.assertEqual(len(check_release.version_errors("v0.1.1", versions)), 1)

    def test_a_pre_release_tag_takes_the_final_or_the_same_version(self):
        self.assertEqual(self.errors("v0.1.1-rc1"), [])
        self.assertEqual(self.errors("v0.1.1-rc1", "0.1.1-rc1"), [])
        self.assertTrue(self.errors("v0.1.1-rc1", "0.1.1-rc2"))
        self.assertTrue(self.errors("v0.1.1", "0.1.1-rc1"))

    def test_a_malformed_tag_fails(self):
        for tag in ("0.1.1", "v0.1", "v0.1.1rc1", "vnext"):
            self.assertTrue(self.errors(tag), tag)

    def test_a_crate_that_is_gone_fails(self):
        self.assertEqual(len(check_release.version_errors("v0.1.1", {})), len(check_release.PROGRAM_CRATES))

    def test_metadata_is_read_by_crate_name(self):
        metadata = {"packages": [{"name": "wolf-host", "version": "1.2.3"}, {"name": "other", "version": "9.9.9"}]}
        self.assertEqual(check_release.crate_versions(metadata), {"wolf-host": "1.2.3", "other": "9.9.9"})

    def test_the_command_fails_on_a_wrong_tag(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(check_release.main(["version", "v999.0.0"]), 1)
        self.assertIn("::error::the tag v999.0.0 does not match", out.getvalue())

    def test_every_crate_reads_the_workspace_version(self):
        root = tomllib.loads((check_release.ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertRegex(root["workspace"]["package"]["version"], r"^\d+\.\d+\.\d+")
        for member in root["workspace"]["members"]:
            manifest = tomllib.loads((check_release.ROOT / member / "Cargo.toml").read_text(encoding="utf-8"))
            self.assertEqual(manifest["package"]["version"], {"workspace": True}, member)

    def test_every_build_job_waits_for_the_version(self):
        docker = (check_release.ROOT / ".github" / "workflows" / "docker.yml").read_text(encoding="utf-8")
        for workflow in (RELEASE_YML, docker):
            for name, text in jobs(workflow).items():
                # linux-start builds nothing and waits for builds that wait for the version.
                if name not in ("version", "release", "linux-start"):
                    self.assertIn("needs: version\n", text, name)
            self.assertIn('check_release.py version "$TAG"', jobs(workflow)["version"])


class Workflow(unittest.TestCase):
    def test_the_image_build_leaves_the_actions_cache_alone(self):
        docker = (check_release.ROOT / ".github" / "workflows" / "docker.yml").read_text(encoding="utf-8")
        self.assertNotRegex(docker, r"(?m)^\s*cache-(from|to):")

    def test_every_windows_architecture_has_its_files_listed(self):
        arches = re.findall(r"- arch: (\w+)", jobs(RELEASE_YML)["windows"])
        listed = {n for n in check_release.expected_files() if n.startswith("easywolf-windows-")}
        built = {f"easywolf-windows-{arch}.{kind}" for arch in arches for kind in ("exe", "zip")}
        self.assertEqual(built, listed)

    def test_the_draft_needs_every_job_that_builds_a_file(self):
        all_jobs = jobs(RELEASE_YML)
        builders = {name for name, text in all_jobs.items() if "actions/upload-artifact@" in text}
        needs = re.search(r"needs: \[([^\]]*)\]", all_jobs["release"]).group(1)
        self.assertLessEqual(builders, {n.strip() for n in needs.split(",")})

    def test_the_linux_files_are_started_before_the_draft(self):
        all_jobs = jobs(RELEASE_YML)
        self.assertIn("needs: [linux, linux-arm64]\n", all_jobs["linux-start"])
        self.assertIn("check_linux_release.sh start", all_jobs["linux-start"])
        self.assertIn("linux-start,", all_jobs["release"])
        for name in ("linux", "linux-arm64"):
            self.assertIn("container: ubuntu:22.04\n", all_jobs[name], name)
            self.assertIn("check_linux_release.sh glibc", all_jobs[name], name)

    def test_the_files_are_checked_before_the_draft(self):
        release = jobs(RELEASE_YML)["release"]
        self.assertLess(release.index("check_release.py files"), release.index("gh release create"))


class SigningKey(unittest.TestCase):
    """The shell of the android job's `Signing key` step, run without the secrets."""

    def script(self) -> str:
        step = jobs(RELEASE_YML)["android"].split("- name: Signing key\n", 1)[1]
        block = step.split("run: |\n", 1)[1]
        lines = []
        for line in block.splitlines():
            if line and not line.startswith("          "):
                break
            lines.append(line[10:])
        return "\n".join(lines)

    def test_only_the_android_job_uses_the_release_environment(self):
        lines = {name: [line.strip() for line in text.splitlines() if line.strip().startswith("environment:")]
                 for name, text in jobs(RELEASE_YML).items()}
        # The environment admits only master and version tags: a run elsewhere has to go without.
        self.assertEqual({name: found for name, found in lines.items() if found}, {"android": [
            "environment: ${{ (github.ref_type == 'tag' || github.ref == 'refs/heads/master') && 'release' || '' }}"]})

    @unittest.skipUnless(sys.platform.startswith("linux"), "runs the step as the Linux runner does")
    def test_a_tag_build_without_a_key_fails(self):
        with tempfile.TemporaryDirectory() as temp:
            env = {"PATH": os.environ["PATH"], "RUNNER_TEMP": temp, "GITHUB_REF_TYPE": "tag",
                   "GITHUB_ENV": str(Path(temp) / "env"), "KEYSTORE_BASE64": "", "KEYSTORE_PASSWORD": ""}
            run = subprocess.run(["bash", "-e", "-c", self.script()], env=env, capture_output=True, text=True)
            self.assertEqual(run.returncode, 1, run.stderr)
            self.assertIn("::error::No Android signing key", run.stdout)
            self.assertFalse((Path(temp) / "env").exists())


if __name__ == "__main__":
    unittest.main()
