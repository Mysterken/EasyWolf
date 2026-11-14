#!/usr/bin/env python3
"""Unit tests for tools/build_docs.py."""

import pathlib
import sys
import unittest
from unittest.mock import patch

Path = pathlib.Path
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from build_docs import assemble_rustdoc_api, get_build_env, parse_args  # noqa: E402


class TestBuildDocs(unittest.TestCase):

    def test_get_build_env(self):
        env = get_build_env()
        self.assertIn("PATH", env)
        path = env["PATH"]
        self.assertIn(".cargo/bin", path)
        self.assertIn(".local/bin", path)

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
        with patch("sys.argv", ["build_docs.py", "--fast", "--serve", "--port", "9090"]):
            args = parse_args()
            self.assertTrue(args.fast)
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


if __name__ == "__main__":
    unittest.main()
