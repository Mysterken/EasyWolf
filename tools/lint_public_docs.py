#!/usr/bin/env python3
"""
tools/lint_public_docs.py

Public documentation hygiene linter and audit inventory for EasyWolf.

Governed surfaces:
  - README.md, CONTRIBUTING.md
  - crates/*/README.md
  - docs/public/**/*.md (excluding generated docs/public/book/**)

Hard rules (fail in default / --strict mode):
  private-re-term     No mentions of reverse engineering, Ghidra, disassembly,
                      decompilers, or raw decompiler symbol names.
  private-meta-ref    No internal tracking IDs (#E-...), Milestone numbers,
                      STATUS.md, docs/spec/, or EasyWolf-private references.
  private-target-path No private local `.targets/` paths (owner_saves,
                      woditor_games, wolf_game*, woditor_versions, etc.).
  heading-emoji       No decorative Unicode emojis in Markdown headings.
  broken-link         No broken relative Markdown links to missing files.
  mermaid-direction   Mermaid diagrams must use top-down (TD/TB) or left-right (LR) flow.
  excessive-hr        Horizontal rules (---) allowed only after hero lead (<=40 lines)
                      or before closing Next Steps / Related footer (max 2 per page).

Advisory metrics (shown in --report mode):
  - Decorative static HTML layout wrappers (feature-grid, trouble-card,
    pipeline-card, companion-item, download-grid, page-toc, arch-feature)
  - GitHub alert counts (> 3 alerts per page flagged)
  - Decorative body emojis and em-dash counts in prose

Opt-out pragma (on the line itself or the line immediately above):
    <!-- lint-public-docs: allow(rule-name) -->

Exit status: 0 clean (or --report without --strict), 1 violations found.
"""

from __future__ import annotations

import argparse
import re
import sys
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS_PUBLIC = ROOT / "docs" / "public"
DOCS_BOOK = DOCS_PUBLIC / "book"

RULE_RE_TERM = "private-re-term"
RULE_META_REF = "private-meta-ref"
RULE_TARGET_PATH = "private-target-path"
RULE_HEADING_EMOJI = "heading-emoji"
RULE_BROKEN_LINK = "broken-link"
RULE_MERMAID_DIR = "mermaid-direction"
RULE_EXCESSIVE_HR = "excessive-hr"

RULES = {
    RULE_RE_TERM: "no reverse engineering, Ghidra, disassembly, or decompiler mentions",
    RULE_META_REF: "no #E-... IDs, Milestone numbers, STATUS.md, docs/spec/, or EasyWolf-private",
    RULE_TARGET_PATH: "no private local .targets/ game or save paths",
    RULE_HEADING_EMOJI: "no decorative Unicode emojis in Markdown headings",
    RULE_BROKEN_LINK: "no broken relative Markdown links to missing local files",
    RULE_MERMAID_DIR: "Mermaid flowcharts must use TD/TB or LR direction (never BT or RL)",
    RULE_EXCESSIVE_HR: "horizontal rules only after hero lead (<=40 lines) or before closing Next Steps/Related footer",
}

RE_TERM_PATTERN = re.compile(
    r"(?:"
    r"reverse[\s-]+engineer\w*"
    r"|\bghidra\b"
    r"|\bdisassembl\w*"
    r"|\bdecompil\w*"
    r"|\bFUN_[0-9a-fA-F]{6,}\b"
    r"|\bDAT_[0-9a-fA-F]{6,}\b"
    r"|\bsub_[0-9a-fA-F]{6,}\b"
    r")",
    re.IGNORECASE,
)

META_REF_PATTERN = re.compile(
    r"(?:"
    r"#E-\d+"
    r"|\bMilestone\s+\d+(?:\.\d+[a-z]?)?\b"
    r"|\bSTATUS\.md\b"
    r"|docs/spec(?:/|\b)"
    r"|\bEasyWolf-private\b"
    r")",
    re.IGNORECASE,
)

# Private .targets/ subpaths (allows .targets/fixtures for public `just setup-samples`).
PRIVATE_TARGET_PATH_PATTERN = re.compile(
    r"\.targets/(?!fixtures(?:/|\b))[A-Za-z0-9_.-]+",
)

# Decorative Unicode emoji ranges (misc symbols, dingbats, pictographs, transport, flags).
EMOJI_PATTERN = re.compile(
    "["
    "\U0001F300-\U0001FAFF"
    "\U00002600-\U000027BF"
    "\U00002B00-\U00002BFF"
    "]"
)

HEADING_PATTERN = re.compile(r"^\s{0,3}#{1,6}\s+(.*)$")
FENCE_PATTERN = re.compile(r"^\s*(`{3,}|~{3,})(.*)$")
MERMAID_BAD_DIR_PATTERN = re.compile(r"^\s*(?:flowchart|graph)\s+(?:BT|RL)\b", re.IGNORECASE)
HR_PATTERN = re.compile(r"^\s*---\s*$")
FOOTER_HEADING_PATTERN = re.compile(
    r"^\s*##\s+(?:Next Steps|Related Documentation|In-Depth Documentation|See Also|Testing|Further Reading)\b",
    re.IGNORECASE,
)
INLINE_CODE_PATTERN = re.compile(r"`[^`]*`")
LINK_PATTERN = re.compile(r"!?\[[^\]]*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
ALLOW_PATTERN = re.compile(r"lint-public-docs:\s*allow\(([^)]+)\)")
ALERT_PATTERN = re.compile(r"^\s*>\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]", re.IGNORECASE)
DECORATIVE_HTML_PATTERN = re.compile(
    r'class=["\'][^"\']*\b('
    r"feature-grid|feature-card|trouble-card|pipeline-card|companion-item|"
    r"download-grid|page-toc|arch-feature"
    r')\b',
    re.IGNORECASE,
)

# Generated mdBook portal routes assembled by tools/build_docs.py.
PORTAL_GENERATED_PREFIXES = ("play/", "api/", "coverage/")


@dataclass
class Violation:
    path: Path
    line: int
    rule: str
    detail: str


@dataclass
class FileReport:
    path: Path
    group: str
    lines: int = 0
    words: int = 0
    violations: list[Violation] = field(default_factory=list)
    decorative_html: int = 0
    alerts: int = 0
    body_emojis: int = 0
    em_dashes: int = 0


def governed_files(root: Path = ROOT) -> list[Path]:
    """Return all governed public Markdown files in stable sorted order."""
    files: list[Path] = []
    for top in ("README.md", "CONTRIBUTING.md"):
        p = root / top
        if p.is_file():
            files.append(p)
    crates_dir = root / "crates"
    if crates_dir.is_dir():
        files.extend(sorted(crates_dir.glob("*/README.md")))
    docs_public = root / "docs" / "public"
    docs_book = docs_public / "book"
    if docs_public.is_dir():
        for p in sorted(docs_public.rglob("*.md")):
            if docs_book in p.parents:
                continue
            files.append(p)
    return files


def classify_group(path: Path, root: Path = ROOT) -> str:
    """Group a governed file by review wave / Diataxis surface."""
    rel = path.relative_to(root).as_posix()
    if rel in ("README.md", "docs/public/README.md", "docs/public/SUMMARY.md"):
        return "Wave 2: Landing"
    if rel.startswith("docs/public/tutorials/"):
        return "Wave 2: Tutorials"
    if rel in ("CONTRIBUTING.md", "docs/public/contributing_workflow.md") or rel.startswith(
        "docs/public/guides/"
    ):
        return "Wave 3: How-To Guides"
    if rel.startswith("crates/"):
        return "Wave 4: Crate READMEs"
    if rel in ("docs/public/formats.md",) or rel.startswith(
        ("docs/public/reference/", "docs/public/schemas/")
    ):
        return "Wave 4: Technical Reference"
    return "Wave 5: Architecture & Deep Dives"


def allowed_rules(line: str, prev_line: str) -> set[str]:
    allowed: set[str] = set()
    for text in (line, prev_line):
        for m in ALLOW_PATTERN.finditer(text):
            for part in m.group(1).split(","):
                part = part.strip()
                if part:
                    allowed.add(part)
    return allowed


def _is_external_or_generated_link(target: str, path: Path, root: Path) -> bool:
    if not target or target.startswith(("#", "http://", "https://", "mailto:", "data:")):
        return True
    if target.startswith("/"):
        return True
    docs_public = root / "docs" / "public"
    if docs_public in path.parents and target.startswith(PORTAL_GENERATED_PREFIXES):
        return True
    return False


def _resolve_link_exists(target: str, path: Path, root: Path) -> bool:
    clean = target.split("#", 1)[0].split("?", 1)[0]
    if not clean:
        return True
    candidate = (path.parent / clean).resolve()
    if candidate.exists():
        return True
    # mdBook converts .md links to .html in some portal links (e.g. quickstart.html).
    if clean.endswith(".html"):
        md_candidate = (path.parent / (clean[:-5] + ".md")).resolve()
        if md_candidate.exists():
            return True
        docs_public = root / "docs" / "public"
        if docs_public in path.parents:
            rel_from_public = clean.lstrip("./")
            if rel_from_public.startswith(PORTAL_GENERATED_PREFIXES):
                return True
    return False


def _strip_comments(line: str, in_comment: bool) -> tuple[str, bool]:
    """Return `line` without its HTML comment text, and whether a comment is still open."""
    visible = []
    while line:
        if in_comment:
            _, end, line = line.partition("-->")
            in_comment = not end
        else:
            before, start, line = line.partition("<!--")
            visible.append(before)
            in_comment = bool(start)
    return "".join(visible), in_comment


def lint_file(path: Path, root: Path = ROOT) -> FileReport:
    text = path.read_text(encoding="utf-8", errors="replace")
    raw_lines = text.splitlines()
    report = FileReport(
        path=path,
        group=classify_group(path, root),
        lines=len(raw_lines),
        words=len(text.split()),
    )

    in_fence = False
    in_comment = False
    in_mermaid = False
    fence_char = ""
    fence_len = 0
    prev_line = ""
    in_frontmatter = bool(raw_lines and raw_lines[0].strip() == "---")
    hero_hr_used = False
    seen_h2 = False
    hr_count = 0

    for idx, line in enumerate(raw_lines, start=1):
        if in_frontmatter:
            if idx > 1 and HR_PATTERN.match(line):
                in_frontmatter = False
            prev_line = line
            continue

        allow = allowed_rules(line, prev_line)

        fence_match = FENCE_PATTERN.match(line)
        if fence_match:
            marker = fence_match.group(1)
            lang = fence_match.group(2).strip().lower()
            if not in_fence:
                in_fence = True
                in_mermaid = lang.startswith("mermaid")
                fence_char = marker[0]
                fence_len = len(marker)
            elif marker[0] == fence_char and len(marker) >= fence_len and line.strip() == marker:
                in_fence = False
                in_mermaid = False
                fence_char = ""
                fence_len = 0
            prev_line = line
            continue

        if in_fence and in_mermaid and RULE_MERMAID_DIR not in allow:
            if MERMAID_BAD_DIR_PATTERN.match(line):
                report.violations.append(
                    Violation(
                        path,
                        idx,
                        RULE_MERMAID_DIR,
                        f"bottom-up/right-left Mermaid direction not allowed: {line.strip()!r}",
                    )
                )

        # Hard privacy / clean-room checks apply both inside and outside code blocks.
        if RULE_RE_TERM not in allow:
            for m in RE_TERM_PATTERN.finditer(line):
                report.violations.append(
                    Violation(path, idx, RULE_RE_TERM, f"banned term {m.group(0)!r}")
                )

        if RULE_META_REF not in allow:
            for m in META_REF_PATTERN.finditer(line):
                report.violations.append(
                    Violation(path, idx, RULE_META_REF, f"internal reference {m.group(0)!r}")
                )

        if RULE_TARGET_PATH not in allow:
            for m in PRIVATE_TARGET_PATH_PATTERN.finditer(line):
                report.violations.append(
                    Violation(path, idx, RULE_TARGET_PATH, f"private path {m.group(0)!r}")
                )

        if not in_fence:
            heading_match = HEADING_PATTERN.match(line)
            if heading_match and line.lstrip().startswith("##"):
                seen_h2 = True
            if heading_match and RULE_HEADING_EMOJI not in allow:
                emojis = EMOJI_PATTERN.findall(heading_match.group(1))
                if emojis:
                    report.violations.append(
                        Violation(
                            path,
                            idx,
                            RULE_HEADING_EMOJI,
                            f"decorative emoji in heading ({''.join(emojis)})",
                        )
                    )

            # A link inside an HTML comment is not published, so its target may be missing.
            prose, in_comment = _strip_comments(INLINE_CODE_PATTERN.sub("", line), in_comment)
            if RULE_BROKEN_LINK not in allow:
                for m in LINK_PATTERN.finditer(prose):
                    target = m.group(1).strip("<>")
                    if _is_external_or_generated_link(target, path, root):
                        continue
                    if not _resolve_link_exists(target, path, root):
                        report.violations.append(
                            Violation(path, idx, RULE_BROKEN_LINK, f"missing link target {target!r}")
                        )

            if HR_PATTERN.match(line) and RULE_EXCESSIVE_HR not in allow:
                prev_non_empty = ""
                for j in range(idx - 2, -1, -1):
                    if raw_lines[j].strip():
                        prev_non_empty = raw_lines[j]
                        break
                next_non_empty = ""
                for j in range(idx, len(raw_lines)):
                    if raw_lines[j].strip():
                        next_non_empty = raw_lines[j]
                        break

                is_after_title = bool(re.match(r"^\s*#\s+", prev_non_empty))
                touches_alert = bool(
                    ALERT_PATTERN.match(next_non_empty) or prev_non_empty.lstrip().startswith(">")
                )
                is_footer_sep = bool(FOOTER_HEADING_PATTERN.match(next_non_empty))
                is_hero_sep = (
                    (not seen_h2) and idx <= 40 and not hero_hr_used and not is_after_title
                )

                if is_after_title or touches_alert:
                    report.violations.append(
                        Violation(path, idx, RULE_EXCESSIVE_HR, "horizontal rule cannot follow H1 title or touch alerts")
                    )
                elif not is_footer_sep and not is_hero_sep:
                    report.violations.append(
                        Violation(path, idx, RULE_EXCESSIVE_HR, "horizontal rule only allowed after hero lead (<=40 lines) or before closing footer heading")
                    )
                elif hr_count >= 2:
                    report.violations.append(
                        Violation(path, idx, RULE_EXCESSIVE_HR, "at most 2 horizontal rules allowed per file")
                    )
                else:
                    hr_count += 1
                    if is_hero_sep and not is_footer_sep:
                        hero_hr_used = True

            # Advisory audit counters.
            if DECORATIVE_HTML_PATTERN.search(line):
                report.decorative_html += 1
            if ALERT_PATTERN.match(line):
                report.alerts += 1
            prose_clean = INLINE_CODE_PATTERN.sub("", line)
            if not heading_match:
                report.body_emojis += len(EMOJI_PATTERN.findall(prose_clean))
            report.em_dashes += prose_clean.count("\u2014")

        prev_line = line

    return report


def format_report(reports: list[FileReport], root: Path = ROOT) -> str:
    out: list[str] = []
    by_group: dict[str, list[FileReport]] = defaultdict(list)
    for r in reports:
        by_group[r.group].append(r)

    total_files = len(reports)
    total_violations = sum(len(r.violations) for r in reports)
    total_html = sum(r.decorative_html for r in reports)
    total_body_emojis = sum(r.body_emojis for r in reports)
    total_em_dashes = sum(r.em_dashes for r in reports)
    high_alert_pages = sum(1 for r in reports if r.alerts > 3)

    out.append(
        f"Public Docs Inventory: {total_files} files | "
        f"{total_violations} hard violations | "
        f"{total_html} decorative HTML lines | "
        f"{total_body_emojis} body emojis | "
        f"{total_em_dashes} em-dashes | "
        f"{high_alert_pages} pages with >3 alerts"
    )
    out.append("")

    for group in sorted(by_group):
        items = by_group[group]
        g_viol = sum(len(r.violations) for r in items)
        g_html = sum(r.decorative_html for r in items)
        g_emoji = sum(r.body_emojis for r in items)
        out.append(
            f"=== {group} ({len(items)} files: {g_viol} violations, "
            f"{g_html} decorative HTML, {g_emoji} body emojis) ==="
        )
        for r in items:
            rel = r.path.relative_to(root).as_posix()
            flags: list[str] = []
            if r.violations:
                flags.append(f"VIOL={len(r.violations)}")
            if r.decorative_html:
                flags.append(f"html={r.decorative_html}")
            if r.alerts > 3:
                flags.append(f"alerts={r.alerts}!")
            if r.body_emojis:
                flags.append(f"emoji={r.body_emojis}")
            if r.em_dashes >= 10:
                flags.append(f"emdash={r.em_dashes}")
            suffix = f"  [{', '.join(flags)}]" if flags else "  [clean]"
            out.append(f"  {rel:58s} {r.words:5d}w{suffix}")
        out.append("")

    if total_violations:
        out.append("=== Hard Violations Detail ===")
        for r in reports:
            for v in r.violations:
                rel = v.path.relative_to(root).as_posix()
                out.append(f"  {rel}:{v.line}: [{v.rule}] {v.detail}")

    return "\n".join(out)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Lint and audit EasyWolf public documentation.")
    parser.add_argument("paths", nargs="*", type=Path, help="Optional subset of files or folders")
    parser.add_argument("--list", action="store_true", help="List enforced rules and exit")
    parser.add_argument(
        "--report",
        action="store_true",
        help="Print full inventory & advisory audit report (exit 0 unless --strict is also passed)",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Exit non-zero if any hard violation is found",
    )
    args = parser.parse_args(argv)

    if args.list:
        for name, desc in RULES.items():
            print(f"  {name:20s} {desc}")
        return 0

    if args.paths:
        files: list[Path] = []
        for p in args.paths:
            resolved = p.resolve()
            if resolved.is_dir():
                files.extend(sorted(resolved.rglob("*.md")))
            elif resolved.is_file():
                files.append(resolved)
    else:
        files = governed_files(ROOT)

    reports = [lint_file(p, ROOT) for p in files]
    violations = [v for r in reports for v in r.violations]

    if args.report:
        print(format_report(reports, ROOT))
        return 1 if (args.strict and violations) else 0

    if not violations:
        print(f"lint_public_docs: {len(files)} file(s) clean")
        return 0

    for v in violations:
        rel = v.path.relative_to(ROOT).as_posix() if v.path.is_relative_to(ROOT) else str(v.path)
        print(f"{rel}:{v.line}: [{v.rule}] {v.detail}")
    print(f"lint_public_docs: {len(violations)} violation(s) across {len(files)} file(s)")
    return 1


if __name__ == "__main__":
    sys.exit(main())
