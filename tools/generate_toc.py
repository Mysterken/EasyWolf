#!/usr/bin/env python3
"""tools/generate_toc.py

Automates Table of Contents generation and positioning across EasyWolf markdown documentation.

Ensures that every document adheres to the standard top hierarchy:
  1. # Document Title (H1)
  2. Lead / Summary Paragraph
  3. <details open class="page-toc"> Table of Contents
  4. Content body / interactive widgets

Usage:
  python3 tools/generate_toc.py                # Standardize all docs in docs/public/
  python3 tools/generate_toc.py --check        # Verify without modifying files
  python3 tools/generate_toc.py --file <path>  # Standardize a single file
"""

import argparse
import re
import sys
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent
DOCS_DIR = ROOT_DIR / "docs" / "public"


def slugify(text: str) -> str:
    """Computes standard mdBook anchor slug for a heading."""
    # Strip markdown links if any: [text](url) -> text
    text = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", text)
    # Strip HTML tags
    text = re.sub(r"<[^>]+>", "", text)
    slug_chars = []
    for c in text.lower():
        if c.isalnum() or c == "_" or c == "-":
            slug_chars.append(c)
        else:
            slug_chars.append("-")
    slug = "".join(slug_chars)
    # mdBook preserves up to two consecutive dashes (e.g. for "word & word")
    slug = re.sub(r"-{3,}", "--", slug)
    return slug.strip("-")


def extract_subsections(content: str) -> str:
    """Extracts and normalizes any existing subsections block from an existing TOC."""
    match = re.search(
        r"<li><strong>(?:Subsections|Detailed Subsections):</strong>\s*<ul>(.*?)</ul>\s*</li>",
        content,
        re.DOTALL | re.IGNORECASE,
    )
    if not match:
        return ""
    inner = match.group(1).strip()
    lines = []
    for line in inner.splitlines():
        line = line.strip()
        if line:
            lines.append(f"        {line}")
    inner_formatted = "\n".join(lines)
    return f"""    <li><strong>Subsections:</strong>
      <ul>
{inner_formatted}
      </ul>
    </li>"""


def clean_heading_text(heading: str) -> str:
    """Strips leading emojis or markdown artifacts from heading text for TOC display."""
    text = re.sub(r"^##\s*", "", heading).strip()
    # Strip markdown formatting like `code` or **bold** for TOC readability
    text = text.replace("`", "").replace("**", "")
    return text


def build_toc_html(headings: list[str], subsections: str = "") -> str:
    """Builds a standardized <details open class="page-toc"> HTML block."""
    items = []
    for h in headings:
        title = clean_heading_text(h)
        # Strip leading decorative emojis from anchor slug calculation
        slug_source = re.sub(r"^[\U00010000-\U0010ffff\u2000-\u32ff\ufe00-\ufeff]+\s*", "", title)
        if not slug_source.strip():
            slug_source = title
        slug = slugify(slug_source)
        items.append(f'    <li><a href="#{slug}">{title}</a></li>')

    if subsections:
        items.append(subsections)

    items_html = "\n".join(items)
    return f"""<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
{items_html}
  </ul>
</details>"""


def process_markdown(content: str) -> str:
    """Parses and updates the Table of Contents in a markdown string."""
    lines = content.splitlines()

    # Find H1
    h1_idx = None
    for i, line in enumerate(lines):
        if line.startswith("# "):
            h1_idx = i
            break

    if h1_idx is None:
        return content

    # Find all H2 headings (excluding TOC summary or code blocks)
    h2_headings = []
    in_code_block = False
    for line in lines:
        if line.startswith("```"):
            in_code_block = not in_code_block
            continue
        if not in_code_block and line.startswith("## "):
            title = line[3:].strip()
            if not title.lower().startswith("table of contents"):
                h2_headings.append(line)

    if len(h2_headings) < 2:
        return content

    # Extract existing subsections if present
    subsections = extract_subsections(content)

    # Build the new TOC
    new_toc = build_toc_html(h2_headings, subsections)

    # Remove any existing <details open class="page-toc">...</details> block
    cleaned_content = re.sub(
        r"<details(?:\s+open)?\s+class=[\"']page-toc[\"']>.*?</details>\s*",
        "",
        content,
        flags=re.DOTALL | re.IGNORECASE,
    )

    cleaned_lines = cleaned_content.splitlines()

    # Re-find H1 in cleaned lines
    h1_idx = None
    for i, line in enumerate(cleaned_lines):
        if line.startswith("# "):
            h1_idx = i
            break

    if h1_idx is None:
        return content

    # Find the insertion point right after the first lead paragraph
    # (Skip empty lines and the H1 line)
    insert_idx = h1_idx + 1
    found_paragraph = False
    while insert_idx < len(cleaned_lines):
        line = cleaned_lines[insert_idx].strip()
        if not found_paragraph:
            if line and not line.startswith("<") and not line.startswith("!"):
                found_paragraph = True
        else:
            # We are after the paragraph; if line is empty or ends paragraph, stop here
            if not line:
                break
            if line.startswith("## ") or line.startswith("<div") or line.startswith("---"):
                break
        insert_idx += 1

    # Insert the new TOC
    result_lines = (
        cleaned_lines[:insert_idx]
        + ["", new_toc, ""]
        + cleaned_lines[insert_idx:]
    )

    # Collapse any triple blank lines
    result = "\n".join(result_lines)
    result = re.sub(r"\n{3,}", "\n\n", result).strip() + "\n"
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate and standardize Table of Contents in markdown.")
    parser.add_argument("--check", action="store_true", help="Check without modifying files; exit 1 if diff found.")
    parser.add_argument("--file", type=Path, help="Process a single markdown file.")
    args = parser.parse_args()

    if args.file:
        files = [args.file]
    else:
        files = sorted(DOCS_DIR.glob("**/*.md"))

    changed_files = []
    for path in files:
        if path.name in ("SUMMARY.md", "README.md"):
            continue
        original = path.read_text(encoding="utf-8")
        updated = process_markdown(original)
        if updated != original:
            changed_files.append(path)
            if not args.check:
                path.write_text(updated, encoding="utf-8")

    if args.check:
        if changed_files:
            print(f"Out of sync TOC in {len(changed_files)} files:")
            for p in changed_files:
                print(f"  - {p.relative_to(ROOT_DIR)}")
            return 1
        print("All Table of Contents are up to date and standardized.")
        return 0

    if changed_files:
        print(f"Updated Table of Contents in {len(changed_files)} files.")
    else:
        print("All Table of Contents already up to date.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
