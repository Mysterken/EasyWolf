#!/usr/bin/env python3
"""Unit tests for tools/lint_public_docs.py."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lint_public_docs as lpd


class LintPublicDocsTests(unittest.TestCase):
    def _write(self, root: Path, rel: str, content: str) -> Path:
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
        return p

    def test_clean_markdown_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write(root, "docs/public/other.md", "# Other\n")
            p = self._write(
                root,
                "docs/public/guide.md",
                "# Playing Games\n\n"
                "EasyWolf is a clean-room behavioral implementation.\n\n"
                "See [Other](other.md) and `.targets/fixtures/sample_en`.\n",
            )
            rep = lpd.lint_file(p, root)
            self.assertEqual(rep.violations, [])

    def test_flags_re_terms_milestones_private_paths_emojis_and_broken_links(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            evidence_token = "#" + "E-123"
            p = self._write(
                root,
                "docs/public/bad.md",
                "# 🚀 Quickstart\n\n"
                f"Built with binary reverse engineering and Ghidra ({evidence_token}, Milestone 21).\n"
                "See docs/spec/vm.md, STATUS.md, and EasyWolf-private.\n"
                "Run against .targets/owner_saves/v200/SaveData01.sav.\n"
                "Broken [link](does_not_exist.md).\n",
            )
            rep = lpd.lint_file(p, root)
            rules = [v.rule for v in rep.violations]
            self.assertIn(lpd.RULE_HEADING_EMOJI, rules)
            self.assertIn(lpd.RULE_RE_TERM, rules)
            self.assertIn(lpd.RULE_META_REF, rules)
            self.assertIn(lpd.RULE_TARGET_PATH, rules)
            self.assertIn(lpd.RULE_BROKEN_LINK, rules)

    def test_allow_pragma_suppresses_specific_rule(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            p = self._write(
                root,
                "docs/public/optout.md",
                "<!-- lint-public-docs: allow(private-target-path) -->\n"
                "Ignore `.targets/custom_dir` in gitignore.\n",
            )
            rep = lpd.lint_file(p, root)
            self.assertEqual(rep.violations, [])

    def test_ignores_links_inside_html_comments_only(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            p = self._write(
                root,
                "docs/public/pictures.md",
                "<!--\n![later](later.png)\n--> [now](now.md) <!-- [no](no.md) -->\n",
            )
            rep = lpd.lint_file(p, root)
            self.assertEqual([v.line for v in rep.violations], [3])
            self.assertIn("now.md", rep.violations[0].detail)

    def test_ignores_links_inside_fenced_code_blocks_and_portal_routes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            p = self._write(
                root,
                "docs/public/README.md",
                "Open [Web Player](play/index.html) and [API](api/index.html).\n\n"
                "```markdown\n"
                "[fake](missing_file.md)\n"
                "```\n",
            )
            rep = lpd.lint_file(p, root)
            self.assertEqual(rep.violations, [])

    def test_counts_advisory_html_alerts_and_body_emojis(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            p = self._write(
                root,
                "docs/public/advisory.md",
                "# Heading\n\n"
                '<div class="feature-grid">🚀 Fast — reliable</div>\n'
                "> [!TIP]\n> One\n"
                "> [!NOTE]\n> Two\n"
                "> [!WARNING]\n> Three\n"
                "> [!IMPORTANT]\n> Four\n",
            )
            rep = lpd.lint_file(p, root)
            self.assertEqual(rep.violations, [])
            self.assertEqual(rep.decorative_html, 1)
            self.assertEqual(rep.alerts, 4)
            self.assertEqual(rep.body_emojis, 1)
            self.assertEqual(rep.em_dashes, 1)

    def test_flags_bad_mermaid_direction(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            p = self._write(
                root,
                "docs/public/diagrams.md",
                "# Diagrams\n\n"
                "```mermaid\nflowchart BT\n  A --> B\n```\n\n"
                "```mermaid\nflowchart TD\n  A --> B\n```\n",
            )
            rep = lpd.lint_file(p, root)
            rules = [v.rule for v in rep.violations]
            self.assertEqual(rules, [lpd.RULE_MERMAID_DIR])

    def test_flags_excessive_and_misplaced_hr(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            valid = self._write(
                root,
                "docs/public/good_hr.md",
                "---\ntitle: Frontmatter\n---\n\n"
                "# Title\n\nHero summary.\n\n---\n\n## Overview\n\nBody.\n\n---\n\n## Next Steps\n\nMore.\n",
            )
            self.assertEqual(lpd.lint_file(valid, root).violations, [])

            invalid = self._write(
                root,
                "docs/public/bad_hr.md",
                "# Title\n\n---\n\n## Section\n\nBody.\n\n---\n\n## Mid Section\n\n"
                "---\n\n> [!NOTE]\n> Alert\n",
            )
            rep = lpd.lint_file(invalid, root)
            hr_viols = [v for v in rep.violations if v.rule == lpd.RULE_EXCESSIVE_HR]
            self.assertEqual(len(hr_viols), 3)


if __name__ == "__main__":
    unittest.main()
