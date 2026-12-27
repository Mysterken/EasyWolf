"""Tests of tools/check_release.py and of what release.yml relies on."""

import re
import tempfile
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


class Workflow(unittest.TestCase):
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

    def test_the_files_are_checked_before_the_draft(self):
        release = jobs(RELEASE_YML)["release"]
        self.assertLess(release.index("check_release.py files"), release.index("gh release create"))


if __name__ == "__main__":
    unittest.main()
