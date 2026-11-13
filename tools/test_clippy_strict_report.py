"""tools/test_clippy_strict_report.py: the summary of `just lint-strict`."""

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import clippy_strict_report  # noqa: E402


def message(crate, code, level="warning"):
    return json.dumps(
        {
            "reason": "compiler-message",
            "target": {"name": crate},
            "message": {"level": level, "code": {"code": code}},
        }
    )


class CountLintsTest(unittest.TestCase):
    def test_counts_clippy_warnings_per_crate_and_lint(self):
        lines = [
            message("wolf_core", "clippy::unwrap_used"),
            message("wolf_core", "clippy::unwrap_used"),
            message("wolf_core", "clippy::indexing_slicing"),
            message("wolf_parsers", "clippy::unwrap_used"),
        ]
        counts = clippy_strict_report.count_lints(lines)
        self.assertEqual(counts["wolf_core"]["clippy::unwrap_used"], 2)
        self.assertEqual(counts["wolf_core"]["clippy::indexing_slicing"], 1)
        self.assertEqual(counts["wolf_parsers"]["clippy::unwrap_used"], 1)

    def test_ignores_rustc_lints_errors_and_other_lines(self):
        lines = [
            message("wolf_core", "unused_variables"),
            message("wolf_core", "clippy::unwrap_used", level="error"),
            json.dumps({"reason": "compiler-artifact"}),
            "not json at all",
            "",
        ]
        self.assertFalse(clippy_strict_report.count_lints(lines))

    def test_render_lists_the_most_frequent_lint_first(self):
        counts = clippy_strict_report.count_lints(
            [message("c", "clippy::a")] + [message("c", "clippy::b")] * 3
        )
        text = clippy_strict_report.render(counts)
        self.assertLess(text.index("clippy::b"), text.index("clippy::a"))
        self.assertIn("total: 4 warnings", text)

    def test_render_of_nothing(self):
        self.assertEqual(clippy_strict_report.render({}), "lint-strict: no warning.")


if __name__ == "__main__":
    unittest.main()
