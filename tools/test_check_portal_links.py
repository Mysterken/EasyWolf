#!/usr/bin/env python3
"""Tests of tools/check_portal_links.py and the README.html pages it expects."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import build_docs  # noqa: E402
import check_portal_links  # noqa: E402

PAGES = "https://example.github.io/Project"


class PortalLinks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.book = self.root / "book"

    def write(self, rel, text):
        path = self.book / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def problems(self, readme=None):
        site = check_portal_links.Site(self.book, PAGES, "/Project")
        return check_portal_links.check_site(site, readme)

    def test_links_that_resolve_are_accepted(self):
        self.write(
            "index.html",
            '<a href="sub/">s</a><a href="sub/page.html#part">p</a>'
            f'<a href="{PAGES}/">h</a><a href="https://elsewhere.invalid/x">e</a>'
            '<a href="mailto:a@example.invalid">m</a>',
        )
        self.write(
            "sub/index.html",
            '<a href="../index.html">up</a><a href="/Project/index.html">a</a>',
        )
        self.write("sub/page.html", '<h2 id="part">Part</h2><a href="#part">here</a>')
        self.assertEqual(self.problems(), [])

    def test_missing_files_anchors_and_wrong_case_are_reported(self):
        self.write(
            "index.html",
            '<a href="gone.html">g</a><a href="Page.html">c</a>'
            '<a href="page.html#nothing">a</a><img src="/elsewhere/x.png">',
        )
        self.write("page.html", "")
        self.assertEqual(len(self.problems()), 4)

    def test_generated_pages_are_targets_but_are_not_read(self):
        self.write("index.html", '<a href="api/crate/index.html#anything">a</a>')
        self.write("api/crate/index.html", '<a href="gone.html">g</a>')
        self.assertEqual(self.problems(), [])

    def test_readme_links_into_the_site_are_checked(self):
        self.write("index.html", "")
        readme = self.root / "README.md"
        readme.write_text(
            f"[a]({PAGES}/) [b]({PAGES}/schemas/README.html)", encoding="utf-8"
        )
        self.assertEqual(
            self.problems(readme),
            [f"README.md: {PAGES}/schemas/README.html: target is missing"],
        )

    def test_a_directory_page_gets_a_readme_name(self):
        self.write("schemas/index.html", "schemas")
        source = self.root / "src"
        (source / "schemas").mkdir(parents=True)
        (source / "schemas" / "README.md").write_text("# Schemas", encoding="utf-8")
        build_docs.alias_readme_pages(source, self.book)
        self.assertEqual(
            (self.book / "schemas" / "README.html").read_text(encoding="utf-8"),
            "schemas",
        )


if __name__ == "__main__":
    unittest.main()
