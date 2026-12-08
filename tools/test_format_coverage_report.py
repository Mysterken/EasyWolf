#!/usr/bin/env python3
"""Unit tests for tools/format_coverage_report.py."""

import json
import pathlib
import shutil
import sys
import tempfile
import unittest

Path = pathlib.Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from format_coverage_report import (  # noqa: E402
    clean_file_path,
    extract_crate_breakdown,
    format_coverage,
    parse_total_metrics,
)



class TestFormatCoverageReport(unittest.TestCase):

    def test_clean_file_path(self):
        # GitHub runner path
        path1 = "/home/runner/work/EasyWolf/EasyWolf/crates/wolf-core/src/event/mod.rs"
        self.assertEqual(clean_file_path(path1), "crates/wolf-core/src/event/mod.rs")

        # Local workspace path
        path2 = "/home/dana/projects/EasyWolf/crates/wolf-parsers/src/database.rs"
        self.assertEqual(clean_file_path(path2), "crates/wolf-parsers/src/database.rs")

        # Relative path
        path3 = "crates/wolf-render/src/rasterizer.rs"
        self.assertEqual(clean_file_path(path3), "crates/wolf-render/src/rasterizer.rs")

    def test_parse_total_metrics(self):
        sample_html = """
        <table>
          <tr><th>Filename</th><th>Regions</th><th>Functions</th><th>Lines</th></tr>
          <tr><td><a href="foo.html">crates/wolf-core/foo.rs</a></td><td>85.0%</td><td>90.0%</td><td>95.0%</td></tr>
          <tr><td>Total</td><td>89.4%</td><td>91.8%</td><td>91.7%</td></tr>
        </table>
        """
        lines, funcs, regions = parse_total_metrics(sample_html)
        self.assertEqual(lines, "91.7%")
        self.assertEqual(funcs, "91.8%")
        self.assertEqual(regions, "89.4%")

    def test_parse_llvm_cov_totals_row_and_missing_fallback(self):
        llvm_html = """
        <table>
          <tr class='column-entry-bold'><td>Filename</td><td>Function Coverage</td><td>Line Coverage</td><td>Region Coverage</td><td>Branch Coverage</td></tr>
          <tr><td><a href='coverage/home/runner/work/EasyWolf/EasyWolf/crates/wolf-core/src/lib.rs.html'>wolf-core/src/lib.rs</a></td><td>96.00% (96/100)</td><td>95.50% (191/200)</td><td>94.00% (47/50)</td><td>- (0/0)</td></tr>
          <tr class='light-row-bold'><td><pre>Totals</pre></td><td class='column-entry-green'><pre> 95.53% (4937/5168)</pre></td><td class='column-entry-green'><pre> 95.01% (39138/41195)</pre></td><td class='column-entry-yellow'><pre> 93.94% (53343/56787)</pre></td><td class='column-entry-gray'><pre> - (0/0)</pre></td></tr>
        </table>
        """
        lines, funcs, regions = parse_total_metrics(llvm_html)
        self.assertEqual(lines, "95.01%")
        self.assertEqual(funcs, "95.53%")
        self.assertEqual(regions, "93.94%")

        crates = extract_crate_breakdown(llvm_html)
        self.assertEqual(list(crates.keys()), ["wolf-core"])
        self.assertEqual(crates["wolf-core"]["lines_pct"], "95.5%")

        # Missing table never fabricates hardcoded numbers.
        self.assertEqual(parse_total_metrics("<h1>Placeholder</h1>"), ("N/A", "N/A", "N/A"))
        self.assertEqual(extract_crate_breakdown("<h1>Placeholder</h1>"), {})

    def test_extract_crate_breakdown(self):
        sample_html = """
        <table>
          <tr><td><a href="foo.html">crates/wolf-core/src/lib.rs</a></td><td>95.0% (95/100)</td></tr>
          <tr><td><a href="bar.html">crates/wolf-parsers/src/lib.rs</a></td><td>100.0% (50/50)</td></tr>
        </table>
        """
        crates = extract_crate_breakdown(sample_html)
        self.assertIn("wolf-core", crates)
        self.assertEqual(crates["wolf-core"]["lines_pct"], "95.0%")
        self.assertIn("wolf-parsers", crates)
        self.assertEqual(crates["wolf-parsers"]["lines_pct"], "100.0%")

    def test_format_coverage_end_to_end(self):
        temp_dir = Path(tempfile.mkdtemp(prefix="cov_test_"))
        try:
            # Create mock coverage files
            style_css = temp_dir / "style.css"
            style_css.write_text("/* llvm-cov original */\nbody { margin: 0; }", encoding="utf-8")

            index_html = temp_dir / "index.html"
            index_html.write_text("""<!DOCTYPE html>
<html>
<head><link rel="stylesheet" href="style.css"></head>
<body>
<h2>Coverage Report</h2>
<table>
  <tr><th>Filename</th><th>Regions</th><th>Functions</th><th>Lines</th></tr>
  <tr><td><a href="sub/mod.rs.html">/runner/work/crates/wolf-core/src/mod.rs</a></td><td>90.0%</td><td>90.0%</td><td>92.0%</td></tr>
  <tr><td>Total</td><td>88.0%</td><td>90.0%</td><td>91.5%</td></tr>
</table>
</body>
</html>""", encoding="utf-8")

            sub_dir = temp_dir / "sub"
            sub_dir.mkdir()
            source_html = sub_dir / "mod.rs.html"
            source_html.write_text("""<!DOCTYPE html>
<html>
<head><link rel="stylesheet" href="../style.css"></head>
<body>
<pre><code>fn test() {}</code></pre>
</body>
</html>""", encoding="utf-8")

            # Run formatter
            format_coverage(temp_dir)

            # Assert style.css updated
            updated_css = style_css.read_text(encoding="utf-8")
            self.assertIn("EasyWolf Modern Coverage Theme", updated_css)

            # Assert index.html modernized
            updated_index = index_html.read_text(encoding="utf-8")
            self.assertIn("easywolf-global-nav", updated_index)
            self.assertIn("cov-dashboard-wrap", updated_index)
            self.assertIn("overflow-x: auto", updated_index)
            self.assertIn('name="viewport"', updated_index)
            self.assertIn("crates/wolf-core/src/mod.rs", updated_index)
            self.assertNotIn("/runner/work/", updated_index)

            # Assert source view updated
            updated_source = source_html.read_text(encoding="utf-8")
            self.assertIn("Back to Coverage Overview", updated_source)
            self.assertIn('href="/EasyWolf/coverage/"', updated_source)
            self.assertIn("easywolf-global-nav", updated_source)

            # Assert reactive Shields.io endpoint JSON badges written
            badge_all = json.loads((temp_dir / "badge.json").read_text(encoding="utf-8"))
            self.assertEqual(badge_all["schemaVersion"], 1)
            self.assertEqual(badge_all["label"], "coverage")
            self.assertEqual(badge_all["message"], "91.5%")
            self.assertEqual(badge_all["color"], "brightgreen")

            badge_core = json.loads((temp_dir / "badge-wolf-core.json").read_text(encoding="utf-8"))
            self.assertEqual(badge_core["message"], "92.0%")
            self.assertEqual(badge_core["color"], "brightgreen")

        finally:
            shutil.rmtree(temp_dir)


if __name__ == "__main__":
    unittest.main()
