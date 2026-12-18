#!/usr/bin/env python3
"""Unit tests for tools/build_docs.py."""

import os
import pathlib
import sys
import unittest
from unittest.mock import patch

Path = pathlib.Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from build_docs import (  # noqa: E402
    assemble_llm_docs,
    assemble_rustdoc_api,
    get_build_env,
    get_site_config,
    parse_args,
    rewrite_portal_urls,
)


class TestBuildDocs(unittest.TestCase):

    def test_get_build_env(self):
        env = get_build_env()
        self.assertIn("PATH", env)
        path = env["PATH"]
        self.assertIn(os.path.join(".cargo", "bin"), path)
        self.assertIn(os.path.join(".local", "bin"), path)

    def test_parse_args_defaults(self):
        with patch("sys.argv", ["build_docs.py"]):
            args = parse_args()
            self.assertFalse(args.no_wasm)
            self.assertFalse(args.no_api)
            self.assertFalse(args.no_coverage)
            self.assertFalse(args.coverage)
            self.assertFalse(args.fast)
            self.assertFalse(args.serve)
            self.assertEqual(args.port, 8080)

    def test_parse_args_custom(self):
        with patch("sys.argv", ["build_docs.py", "--fast", "--llm-only", "--serve", "--port", "9090"]):
            args = parse_args()
            self.assertTrue(args.fast)
            self.assertTrue(args.llm_only)
            self.assertTrue(args.serve)
            self.assertEqual(args.port, 9090)

    def test_assemble_rustdoc_api_keeps_wolf_ui(self):
        import tempfile
        from unittest.mock import patch
        import build_docs

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            docs_dir = root / "docs" / "public"
            book_dir = docs_dir / "book"
            target_doc = root / "target" / "doc"
            for crate in ("wolf_core", "wolf_ui", "main"):
                crate_dir = target_doc / crate
                crate_dir.mkdir(parents=True)
                (crate_dir / "index.html").write_text("<html></html>", encoding="utf-8")
            (target_doc / "crates.js").write_text("window.ALL_CRATES = [];\n", encoding="utf-8")
            docs_dir.mkdir(parents=True, exist_ok=True)
            (docs_dir / "api-index.html").write_text("<html>hub</html>", encoding="utf-8")

            with (
                patch.object(build_docs, "ROOT_DIR", root),
                patch.object(build_docs, "DOCS_DIR", docs_dir),
                patch.object(build_docs, "BOOK_DIR", book_dir),
            ):
                assemble_rustdoc_api({}, rebuild=False)

            api_dir = book_dir / "api"
            self.assertTrue((api_dir / "wolf_ui" / "index.html").exists())
            self.assertTrue((api_dir / "wolf_android" / "index.html").exists())
            crates_js = (api_dir / "crates.js").read_text(encoding="utf-8")
            self.assertIn("'wolf_ui'", crates_js)

    def test_assemble_llm_docs_generates_endpoints(self):
        import tempfile
        import build_docs

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            docs_dir = root / "docs" / "public"
            book_dir = docs_dir / "book"
            (docs_dir / "reference").mkdir(parents=True)
            (docs_dir / "schemas").mkdir(parents=True)
            (docs_dir / "README.md").write_text("# Intro\nHello", encoding="utf-8")
            (docs_dir / "architecture.md").write_text("# Arch\nPipeline", encoding="utf-8")
            (docs_dir / "tutorials").mkdir(parents=True)
            (docs_dir / "tutorials" / "quickstart.md").write_text("# Quick\nStart", encoding="utf-8")
            (docs_dir / "reference" / "llms.md").write_text("# LLM Docs\nGuide", encoding="utf-8")
            (docs_dir / "schemas" / "wolf_map.ksy").write_text("meta:\n  id: wolf_map\n", encoding="utf-8")
            (docs_dir / "SUMMARY.md").write_text(
                "# Summary\n\n[Introduction](README.md)\n\n"
                "# Tutorials\n\n- [Quickstart](tutorials/quickstart.md)\n\n"
                "# Reference\n\n- [AI & LLM Documentation](reference/llms.md)\n\n"
                "# Architecture\n\n- [Architecture](architecture.md)\n"
                "- [Live Web Player](play/index.html)\n",
                encoding="utf-8",
            )
            (book_dir / "reference").mkdir(parents=True)
            (book_dir / "index.html").write_text("<html><head></head><body></body></html>", encoding="utf-8")
            (book_dir / "reference" / "llms.html").write_text("<html><head></head><body></body></html>", encoding="utf-8")
            crate_dir = root / "crates" / "wolf-core"
            crate_dir.mkdir(parents=True)
            (crate_dir / "README.md").write_text("# wolf-core\nVM runtime", encoding="utf-8")

            with (
                patch.object(build_docs, "ROOT_DIR", root),
                patch.object(build_docs, "DOCS_DIR", docs_dir),
                patch.object(build_docs, "BOOK_DIR", book_dir),
            ):
                assemble_llm_docs()
                # Second call verifies idempotent <link rel="alternate"> injection.
                assemble_llm_docs()

            self.assertTrue((book_dir / "README.md").exists())
            self.assertTrue((book_dir / "reference" / "llms.md").exists())
            self.assertTrue((book_dir / "crates" / "wolf-core.md").exists())

            llms_txt = (book_dir / "llms.txt").read_text(encoding="utf-8")
            self.assertIn("# EasyWolf", llms_txt)
            self.assertIn("llms-architecture.txt", llms_txt)
            self.assertIn("llms-formats.txt", llms_txt)
            self.assertIn("llms-guides.txt", llms_txt)
            self.assertIn("llms-crates.txt", llms_txt)
            self.assertIn("reference/llms.md", llms_txt)
            self.assertIn("crates/wolf-core.md", llms_txt)
            self.assertIn("schemas/wolf_map.ksy", llms_txt)
            self.assertNotIn("play/index.html", llms_txt)

            self.assertIn("<!-- Source: architecture.md -->", (book_dir / "llms-architecture.txt").read_text(encoding="utf-8"))
            self.assertIn("<!-- Source: reference/llms.md -->", (book_dir / "llms-formats.txt").read_text(encoding="utf-8"))
            self.assertIn("<!-- Source: tutorials/quickstart.md -->", (book_dir / "llms-guides.txt").read_text(encoding="utf-8"))
            self.assertIn("<!-- Source: crates/wolf-core.md -->", (book_dir / "llms-crates.txt").read_text(encoding="utf-8"))

            root_html = (book_dir / "index.html").read_text(encoding="utf-8")
            self.assertEqual(root_html.count('type="text/markdown"'), 1)
            self.assertIn('href="README.md"', root_html)
            ref_html = (book_dir / "reference" / "llms.html").read_text(encoding="utf-8")
            self.assertIn('href="../reference/llms.md"', ref_html)
            self.assertIn('href="../llms.txt"', ref_html)

            llms_full = (book_dir / "llms-full.txt").read_text(encoding="utf-8")
            self.assertIn("<!-- Source: README.md -->", llms_full)
            self.assertIn("<!-- Source: reference/llms.md -->", llms_full)
            self.assertIn("<!-- Source: crates/wolf-core.md -->", llms_full)

    def test_get_site_config_and_rewrite_portal_urls(self):
        import os
        import tempfile

        slug, repo_url, pages_url, base_path = get_site_config({"EASYWOLF_REPO": "Alice/MyWolf"})
        self.assertEqual(slug, "Alice/MyWolf")
        self.assertEqual(repo_url, "https://github.com/Alice/MyWolf")
        self.assertEqual(pages_url, "https://alice.github.io/MyWolf")
        self.assertEqual(base_path, "/MyWolf")

        with tempfile.TemporaryDirectory() as tmp:
            book_dir = Path(tmp)
            (book_dir / "index.html").write_text(
                '<a href="/EasyWolf/api/">API</a><a href="https://github.com/Mysterken/EasyWolf">GH</a>',
                encoding="utf-8",
            )
            (book_dir / "llms.txt").write_text(
                "- [Intro](https://mysterken.github.io/EasyWolf/README.md)\n",
                encoding="utf-8",
            )
            with patch.dict(
                os.environ,
                {"EASYWOLF_REPO": "Alice/MyWolf", "EASYWOLF_PAGES_URL": "https://docs.example.org/wolf/"},
                clear=False,
            ):
                rewrite_portal_urls(book_dir)

            html = (book_dir / "index.html").read_text(encoding="utf-8")
            self.assertIn('href="/MyWolf/api/"', html)
            self.assertIn('href="https://github.com/Alice/MyWolf"', html)
            llms = (book_dir / "llms.txt").read_text(encoding="utf-8")
            self.assertIn("https://docs.example.org/wolf/README.md", llms)


if __name__ == "__main__":
    unittest.main()
