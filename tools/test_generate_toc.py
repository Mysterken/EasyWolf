#!/usr/bin/env python3
"""tools/test_generate_toc.py

Unit tests for tools/generate_toc.py.
"""

import pathlib
import sys
import unittest

Path = pathlib.Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from generate_toc import build_toc_html, clean_heading_text, extract_subsections, process_markdown, slugify  # noqa: E402


class TestGenerateToc(unittest.TestCase):

    def test_slugify(self):
        self.assertEqual(slugify("Getting Started"), "getting-started")
        self.assertEqual(slugify("Typography & Text Rendering"), "typography--text-rendering")
        self.assertEqual(slugify("Section 1.2: Advanced Features!"), "section-1-2--advanced-features")
        self.assertEqual(slugify("[Link Title](https://example.com)"), "link-title")
        self.assertEqual(slugify("<code>Code Tag</code> in Title"), "code-tag-in-title")

    def test_clean_heading_text(self):
        self.assertEqual(clean_heading_text("## Normal Heading"), "Normal Heading")
        self.assertEqual(clean_heading_text("## `code_example()` and Details"), "code_example() and Details")

    def test_extract_subsections(self):
        content = """<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#foo">Foo</a></li>
    <li><strong>Subsections:</strong>
      <ul>
        <li><a href="sub.html">Sub Page</a></li>
      </ul>
    </li>
  </ul>
</details>"""
        sub = extract_subsections(content)
        self.assertIn("Sub Page", sub)
        self.assertIn("Subsections", sub)

    def test_process_markdown_standardizes_toc(self):
        md = """# My Document Title

A concise summary of the document and its goals.

## First Section

Content for first section.

## Second Section

Content for second section.
"""
        result = process_markdown(md)
        self.assertIn('<details open class="page-toc">', result)
        self.assertIn('<a href="#first-section">First Section</a>', result)
        self.assertIn('<a href="#second-section">Second Section</a>', result)
        # Verify TOC is positioned below the summary
        self.assertTrue(result.index("A concise summary") < result.index('<details open class="page-toc">'))
        self.assertTrue(result.index('<details open class="page-toc">') < result.index("## First Section"))

    def test_process_markdown_repositions_outlier_toc(self):
        md = """# Document

Summary line.

<div class="interactive-tool">
  A big tool that was accidentally placed above the TOC.
</div>

<details open class="page-toc">
  <summary>Old TOC</summary>
  <ul>
    <li><a href="#first">First</a></li>
  </ul>
</details>

## First Section

Text.

## Second Section

Text.
"""
        result = process_markdown(md)
        # The new TOC must be positioned before the interactive tool
        self.assertTrue(result.index("Summary line.") < result.index('<details open class="page-toc">'))
        self.assertTrue(result.index('<details open class="page-toc">') < result.index('<div class="interactive-tool">'))


if __name__ == "__main__":
    unittest.main()
