#!/usr/bin/env python3
"""Tests of tools/run_tool_tests.py: what it reports of a suite."""

import contextlib
import io
import os
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import run_tool_tests as runner  # noqa: E402

SUITE = """
import unittest

class T(unittest.TestCase):
    def test_passes(self):
        pass

    @unittest.skip("needs a thing\\nthat is not here")
    def test_left_out(self):
        pass
"""


class ReportTest(unittest.TestCase):
    def run_in(self, folder, source):
        pathlib.Path(folder, "suite_under_test.py").write_text(source, encoding="utf-8")
        before = os.getcwd()
        os.chdir(folder)
        try:
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = runner.report([runner.run_suite("suite_under_test.py")])
        finally:
            os.chdir(before)
        return code, out.getvalue(), err.getvalue()

    def test_a_skipped_test_is_named_with_its_reason(self):
        with tempfile.TemporaryDirectory() as tmp:
            code, out, _ = self.run_in(tmp, SUITE)
        self.assertEqual(code, 0)
        self.assertIn("Ran 2 tests", out)
        self.assertIn("1 skipped", out)
        self.assertIn("suite_under_test.T.test_left_out: needs a thing that is not here", out)

    def test_a_failing_suite_fails_the_run_with_its_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            code, _, err = self.run_in(tmp, SUITE.replace("        pass\n", "        self.fail('boom')\n", 1))
        self.assertEqual(code, 1)
        self.assertIn("boom", err)


if __name__ == "__main__":
    unittest.main()
