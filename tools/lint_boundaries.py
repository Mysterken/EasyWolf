#!/usr/bin/env python3
"""
tools/lint_boundaries.py

Architectural boundary and public codebase comment hygiene linter.

Core architectural rules:
  frontend-logic     Platform frontends (wolf-desktop, wolf-android, wolf-web) hold no
                     gameplay logic (opcodes, event commands, variable-store math).
  disassembly-ref    No load addresses (0x004xxxxx), decompiler names (FUN_, DAT_, sub_),
                     x86 assembly, CPU registers, calling conventions, or native binary
                     object offsets in comments or documentation.
  fixture-path       Rust tests read frozen fixtures, never `.targets/` or live game
                     folders or aliases.

Comment hygiene rules (across crates/, fuzz/, tracked tools/, justfile):
  private-re-term    No reverse-engineering, Ghidra/IDA/Rizin/objdump, decompiler,
                     disassembly, standalone REA, or `#E-...` evidence IDs.
  private-meta-ref   No internal milestone, pillar, or wave tags.
  out-of-repo-doc    No `docs/spec/`, `STATUS.md`, `EasyWolf-private`, `milestone.md`,
                     or references to `*.md` files that do not exist in the public repo.
  private-target-ref No `.targets/` (outside `fixtures`), `owner_saves`, `woditor_games`,
                     `woditor_versions`, or `wolf_game*` paths in comments/docs.
  workflow-jargon    No internal agent names, handoff jargon, torture runs, or
                     owner-specific phrasing.
  file-path-banner   No leading file-path banner comments (`// crates/...`, `# tools/...`).

Run from anywhere:
    python3 tools/lint_boundaries.py            # check crates/, fuzz/, tracked tools/, justfile
    python3 tools/lint_boundaries.py --list     # print rules and exit
    python3 tools/lint_boundaries.py PATH...    # check specific files or directories

Opt out one rule on the line itself or the line immediately above:
    // lint-boundaries: allow(<rule-name>)
    # lint-boundaries: allow(<rule-name>)

Exit status: 0 clean, 1 violations found, 2 usage error.
"""

from __future__ import annotations

import argparse
import ast
import functools
import io
import re
import subprocess
import sys
import tokenize
import tomllib
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"
FUZZ = ROOT / "fuzz"
TOOLS = ROOT / "tools"
JUSTFILE = ROOT / "justfile"

FRONTENDS = ("wolf-desktop", "wolf-android", "wolf-web")

RULE_FRONTEND = "frontend-logic"
RULE_REGISTRY = "frontend-registry"
RULE_DISASSEMBLY = "disassembly-ref"
RULE_FIXTURE = "fixture-path"
RULE_RE_TERM = "private-re-term"
RULE_META_REF = "private-meta-ref"
RULE_OUT_OF_REPO_DOC = "out-of-repo-doc"
RULE_PRIVATE_TARGET = "private-target-ref"
RULE_WORKFLOW_JARGON = "workflow-jargon"
RULE_FILE_PATH_BANNER = "file-path-banner"

RULES = {
    RULE_FRONTEND: "no gameplay logic (opcodes, event commands, variable-store math) in "
    + ", ".join(FRONTENDS),
    RULE_REGISTRY: "the container readers of " + ", ".join(FRONTENDS)
    + " come from wolf_plugin::container_registry(), never a registry of their own",
    RULE_DISASSEMBLY: (
        "no disassembly load addresses, decompiler symbols, x86 assembly/registers, "
        "or binary object offsets"
    ),
    RULE_FIXTURE: "tests read frozen fixtures, never `.targets/` or a live game folder or alias",
    RULE_RE_TERM: "no reverse-engineering, decompiler/disassembler, REA, or `#E-...` references",
    RULE_META_REF: "no internal milestone, pillar, or wave tags",
    RULE_OUT_OF_REPO_DOC: "no private spec paths, internal ledgers, or missing `.md` filenames",
    RULE_PRIVATE_TARGET: "no private `.targets/` or local fixture-collection names in comments/docs",
    RULE_WORKFLOW_JARGON: "no internal multi-agent workflow or owner/torture jargon",
    RULE_FILE_PATH_BANNER: "no leading file-path banner comments (`// crates/...`, `# tools/...`)",
}

# Files whose tests intentionally inspect `.targets/` names or player-only terms.
FIXTURE_PATH_ALLOWED = {
    "crates/wolf-parsers/tests/it/player_only_surface_test.rs": (
        "reads only the folder names of `.targets/` to guard player-only surface hygiene"
    ),
}

# Files whose job is managing local `.targets/` fixture freezing/setup or linting rules.
PRIVATE_TARGET_ALLOWED = {
    "tools/fixtures.toml",
    "tools/freeze_fixtures.py",
    "tools/test_freeze_fixtures.py",
    "tools/setup_samples.py",
    "tools/test_setup_samples.py",
    "crates/wolf-parsers/tests/it/player_only_surface_test.rs",
}

SELF_EXEMPT_FILES = {
    "tools/lint_boundaries.py",
    "tools/test_lint_boundaries.py",
    "tools/lint_public_docs.py",
    "tools/test_lint_public_docs.py",
    "tools/test_ksy_schemas.py",
}

# What counts as gameplay logic in a frontend's production code. Matched against code
# with comments and string literals removed.
FRONTEND_PATTERNS: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"\bEventCommand\b"), "decodes event commands"),
    (re.compile(r"\bcommand_type\b"), "reads an event command's opcode"),
    (re.compile(r"[Oo]pcode"), "refers to opcodes"),
    (re.compile(r"\bVariableStore\b"), "touches the variable store"),
    (
        re.compile(r"\b(?:get|set)_(?:self_|common_|string_)?variable\b"),
        "reads or writes a game variable",
    ),
    (re.compile(r"\bwolf_core::(?:interpreter|variables)\b"), "reaches into the event VM"),
    (re.compile(r"\bwolf_parsers::command\b"), "reaches into the command encoding"),
)

# A registry built in a front end instead of asked of the plugin crate (`crates/wolf-plugin`),
# which would leave that player out of a plugged build. `Rc::default()` is the unnamed form, met
# on a line about a registry or in the streaming entry.
REGISTRY_PATTERNS: tuple[re.Pattern[str], ...] = (
    re.compile(r"\bContainerRegistry::(?:builtin|default)\s*\("),
    re.compile(r"(?:registry|stream_game_with\s*\().*\bRc::default\s*\(\s*\)"),
)

# Load addresses of the original binary (0x00400000..0x00C00000), decompiler symbol names,
# x86 assembly/calling conventions, and native binary object offsets (e.g. `[eax+0x8]`, `[pic+0x460]`).
ADDRESS = re.compile(
    r"""
    \b0x00[4-9A-Ba-b][0-9A-Fa-f_]{5,}\b
    | \b(?:FUN|DAT|LAB|PTR|SUB|UNK|thunk_FUN)_[0-9A-Fa-f]{5,}\b
    | \bsub_[0-9A-Fa-f]{5,}\b
    """,
    re.VERBOSE,
)

BINARY_INTERNALS = re.compile(
    r"""
    (?i:\b(?:__thiscall|__stdcall|__fastcall|__cdecl)\b)
    | (?i:\b(?:mov|cmp|lea|add|sub|test|xor|push|pop|call|jmp)\s+(?:DWORD|WORD|BYTE)\s+PTR\b)
    | (?i:\[\s*(?:eax|ebx|ecx|edx|esi|edi|ebp|esp|this|pic|interp|character|hero|map|event|game|obj|ctx|state|vm)\s*[+-]\s*0x[0-9a-f]+\s*\])
    """,
    re.VERBOSE,
)

RE_TERM_PATTERN = re.compile(
    r"(?i:\b(?:ghidra|rizin|radare2?|ida\s+pro|objdump|decompil\w*|disassembl\w*|"
    r"reverse[\s-]+engineer\w*|binary\s+scout)\b)|\bREA\b|#E-\d+"
)

META_REF_PATTERN = re.compile(
    r"\b(?:milestone\s+\d+(?:\.\d+[a-z]?)?|pillar\s+\d+|wave\s+\d+[a-z]?)\b",
    re.IGNORECASE,
)

OUT_OF_REPO_DOC_EXPLICIT = re.compile(
    r"(?:docs/spec/|STATUS\.md\b|EasyWolf-private\b|milestone\.md\b|evidence_log\.md\b|sessions_log\.md\b)",
    re.IGNORECASE,
)
URL_PATTERN = re.compile(r"https?://\S+", re.IGNORECASE)
MD_REF_PATTERN = re.compile(r"(?<![A-Za-z0-9_./:-])([A-Za-z0-9_.-]+\.md)\b")

PRIVATE_TARGET_PATTERN = re.compile(
    r"\.targets(?![/\\]fixtures\b)|\b(?:owner_saves|woditor_games|woditor_versions|wolf_game(?:_[a-z0-9_]+)?)\b",
    re.IGNORECASE,
)

WORKFLOW_JARGON_PATTERN = re.compile(
    r"\b(?:antigravity|claude\s+code|handoff|binary\s+scout|the\s+architect|"
    r"torture\s+(?:run|probe|test|map)|"
    r"owner(?:'s\s+(?:displays|machine|pc|saves)|\s+saved\s+natively|\s+has\s+not\s+captured))\b",
    re.IGNORECASE,
)

FILE_PATH_BANNER_PATTERN = re.compile(
    r"^\s*(?:///?|//!|/\*|#)\s*(?:crates|fuzz|tools)/[^\s*]+\.[a-z0-9]+(?:\s*\*/)?\s*$",
    re.IGNORECASE,
)

ALLOW = re.compile(r"lint-boundaries:\s*allow\(([a-z-]+(?:\s*,\s*[a-z-]+)*)\)")

# Comments, string literals and character literals of Rust (and Slint) source.
RUST_TOKEN = re.compile(
    r"""
    (?P<line>//[^\n]*)
    | (?P<block>/\*.*?\*/)
    | (?P<raw>b?r(?P<hashes>\#*)".*?"(?P=hashes))
    | (?P<str>b?"(?:\\.|[^"\\])*")
    | (?P<char>b?'(?:\\(?:x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]+\}|.)|[^'\\\n])')
    """,
    re.VERBOSE | re.DOTALL,
)

# JS comments and string/template literals.
JS_TOKEN = re.compile(
    r"""
    (?P<line>//[^\n]*)
    | (?P<block>/\*.*?\*/)
    | (?P<str>"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`)
    """,
    re.VERBOSE | re.DOTALL,
)

PS_BLOCK_COMMENT = re.compile(r"<#.*?#>", re.DOTALL)
JUST_DOC_ATTR = re.compile(r"""^\s*\[doc\((?P<quote>['"])(.*?)(?P=quote)\)\]""")


@dataclass(frozen=True)
class Violation:
    path: str
    line: int
    rule: str
    message: str

    def __str__(self) -> str:
        return f"{self.path}:{self.line}: [{self.rule}] {self.message}"


@functools.lru_cache(maxsize=4)
def public_md_names(root: Path = ROOT) -> frozenset[str]:
    """Lowercase basenames of all Markdown files tracked/published inside the public repo."""
    names: set[str] = set()
    for p in root.glob("*.md"):
        if p.name != "STATUS.md":
            names.add(p.name.lower())
    docs_pub = root / "docs" / "public"
    if docs_pub.is_dir():
        for p in docs_pub.rglob("*.md"):
            if "book" not in p.relative_to(docs_pub).parts:
                names.add(p.name.lower())
    if (root / "crates").is_dir():
        for p in (root / "crates").rglob("*.md"):
            names.add(p.name.lower())
    return frozenset(names)


@functools.lru_cache(maxsize=4)
def tracked_tool_files(root: Path = ROOT) -> frozenset[str] | None:
    """Return repo-relative paths of tracked files under tools/ via git ls-files, or None."""
    try:
        proc = subprocess.run(
            ["git", "ls-files", "tools/"],
            cwd=root,
            capture_output=True,
            text=True,
            check=True,
        )
        return frozenset(line.strip() for line in proc.stdout.splitlines() if line.strip())
    except (OSError, subprocess.CalledProcessError):
        return None


def live_folders() -> tuple[str, ...]:
    """The live folders of `.targets/` and their aliases (tools/fixtures.toml)."""
    config = ROOT / "tools" / "fixtures.toml"
    data = tomllib.loads(config.read_text(encoding="utf-8"))
    return tuple(data.get("live", {}).get("folders", ()))


def live_path_pattern() -> re.Pattern[str]:
    names = "|".join(re.escape(name) for name in sorted(live_folders(), key=len, reverse=True))
    return re.compile(rf"^(?:\.\.[/\\])*(?:{names})[/\\]")


TARGETS_PATH = re.compile(r"""\.targets(?![\w.-])(?![/\\]fixtures(?:[/\\"#]|$))""")
ROLE_SAVE = re.compile(r"^sample_[\w.-]*[/\\]Save[/\\]")

TEST_FILE = re.compile(r"(?:^|/)(?:tests?|benches|examples)/|(?:^|/)(?:tests|[a-z_]+_tests?)\.rs$")
TEST_MODULE = re.compile(r"^\s*#\[cfg\(test\)\]", re.MULTILINE)


def split_rust(text: str) -> tuple[str, list[tuple[int, str]]]:
    """Returns `text` with comments and literals blanked out and comments as `(line, text)`."""
    comments: list[tuple[int, str]] = []
    pieces: list[str] = []
    last = 0
    for match in RUST_TOKEN.finditer(text):
        pieces.append(text[last : match.start()])
        token = match.group(0)
        start_line = text.count("\n", 0, match.start()) + 1
        if match.lastgroup in ("line", "block"):
            for offset, line in enumerate(token.split("\n")):
                comments.append((start_line + offset, line))
        pieces.append("".join("\n" if ch == "\n" else " " for ch in token))
        last = match.end()
    pieces.append(text[last:])
    return "".join(pieces), comments


def extract_js_comments(text: str) -> list[tuple[int, str]]:
    comments: list[tuple[int, str]] = []
    for match in JS_TOKEN.finditer(text):
        if match.lastgroup not in ("line", "block"):
            continue
        start_line = text.count("\n", 0, match.start()) + 1
        for offset, line in enumerate(match.group(0).split("\n")):
            comments.append((start_line + offset, line))
    return comments


def extract_python_comments_and_docstrings(text: str) -> list[tuple[int, str]]:
    entries: list[tuple[int, str]] = []
    try:
        for tok in tokenize.generate_tokens(io.StringIO(text).readline):
            if tok.type == tokenize.COMMENT:
                if tok.start[0] == 1 and tok.string.startswith("#!"):
                    continue
                entries.append((tok.start[0], tok.string))
    except tokenize.TokenError:
        for number, line in enumerate(text.splitlines(), start=1):
            if "#" in line:
                _, _, comment = line.partition("#")
                if not (number == 1 and line.startswith("#!")):
                    entries.append((number, "#" + comment))

    try:
        tree = ast.parse(text)
    except SyntaxError:
        return entries

    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            if not node.body:
                continue
            first = node.body[0]
            if (
                isinstance(first, ast.Expr)
                and isinstance(first.value, ast.Constant)
                and isinstance(first.value.value, str)
            ):
                doc_lines = first.value.value.splitlines()
                end_line = getattr(first, "end_lineno", first.lineno)
                start_line = first.lineno
                # Approximate per-line numbers cleanly; multi-line strings start on `first.lineno`
                # and may close on `end_line`.
                for idx, doc_line in enumerate(doc_lines):
                    line_no = min(start_line + idx, end_line)
                    entries.append((line_no, doc_line))
    return entries


def extract_hash_comments(text: str, *, powershell: bool = False) -> list[tuple[int, str]]:
    entries: list[tuple[int, str]] = []
    for number, line in enumerate(text.splitlines(), start=1):
        if number == 1 and line.startswith("#!"):
            continue
        if "#" in line and not line.lstrip().startswith("<#"):
            # Skip URL fragments inside quoted strings on recipe command lines where unambiguous,
            # while still checking shell `#` comments and `[doc(...)]` strings in justfile.
            stripped = line.lstrip()
            if stripped.startswith("#"):
                entries.append((number, line))
            elif " #" in line:
                entries.append((number, "#" + line.split(" #", 1)[1]))
        if not powershell:
            doc_m = JUST_DOC_ATTR.match(line)
            if doc_m:
                entries.append((number, doc_m.group(2)))
    if powershell:
        for m in PS_BLOCK_COMMENT.finditer(text):
            start_line = text.count("\n", 0, m.start()) + 1
            for offset, block_line in enumerate(m.group(0).splitlines()):
                entries.append((start_line + offset, block_line))
    return entries


def allowed_rules(lines: list[str], number: int) -> set[str]:
    """The rules line `number` (1-based) opts out of, on itself or the line above."""
    rules: set[str] = set()
    for index in (number - 1, number - 2):
        if 0 <= index < len(lines):
            for found in ALLOW.finditer(lines[index]):
                rules.update(part.strip() for part in found.group(1).split(","))
    return rules


def check_comment_hygiene(
    relative: str,
    entries: Iterable[tuple[int, str]],
    lines: list[str],
    *,
    root: Path = ROOT,
    md_names: frozenset[str] | None = None,
) -> list[Violation]:
    """Run all 6 comment/doc hygiene rules over `(line_number, text)` entries."""
    violations: list[Violation] = []
    known_mds = md_names if md_names is not None else public_md_names(root)

    for number, raw_subject in entries:
        allow = allowed_rules(lines, number)
        subject = ALLOW.sub("", raw_subject)

        if RULE_DISASSEMBLY not in allow:
            found = ADDRESS.search(subject) or BINARY_INTERNALS.search(subject)
            if found:
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_DISASSEMBLY,
                        "comment quotes disassembly/binary internals: " + found.group(0),
                    )
                )

        if RULE_RE_TERM not in allow:
            found = RE_TERM_PATTERN.search(subject)
            if found:
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_RE_TERM,
                        "comment contains reverse-engineering/evidence term: " + found.group(0),
                    )
                )

        if RULE_META_REF not in allow:
            found = META_REF_PATTERN.search(subject)
            if found:
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_META_REF,
                        "comment contains internal milestone/wave/pillar reference: "
                        + found.group(0),
                    )
                )

        if RULE_OUT_OF_REPO_DOC not in allow:
            found = OUT_OF_REPO_DOC_EXPLICIT.search(subject)
            if found:
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_OUT_OF_REPO_DOC,
                        "comment references private/internal documentation: " + found.group(0),
                    )
                )
            else:
                without_urls = URL_PATTERN.sub("", subject)
                for md_match in MD_REF_PATTERN.finditer(without_urls):
                    md_name = md_match.group(1)
                    if md_name.lower() not in known_mds:
                        violations.append(
                            Violation(
                                relative,
                                number,
                                RULE_OUT_OF_REPO_DOC,
                                f"comment references non-public Markdown file: {md_name}",
                            )
                        )
                        break

        if relative not in PRIVATE_TARGET_ALLOWED and RULE_PRIVATE_TARGET not in allow:
            found = PRIVATE_TARGET_PATTERN.search(subject)
            if found:
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_PRIVATE_TARGET,
                        "comment references private `.targets/` or fixture folder: "
                        + found.group(0),
                    )
                )

        if RULE_WORKFLOW_JARGON not in allow:
            found = WORKFLOW_JARGON_PATTERN.search(subject)
            if found:
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_WORKFLOW_JARGON,
                        "comment contains internal agent/workflow jargon: " + found.group(0),
                    )
                )

        if number <= 3 and RULE_FILE_PATH_BANNER not in allow:
            if FILE_PATH_BANNER_PATTERN.match(subject):
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_FILE_PATH_BANNER,
                        "comment is a redundant file-path banner: " + subject.strip(),
                    )
                )

    return violations


def is_test_path(relative: str) -> bool:
    return bool(TEST_FILE.search(relative))


def production_part(code: str) -> str:
    """Code up to the file's `#[cfg(test)]` module, whose lines are blanked to keep line numbers."""
    match = TEST_MODULE.search(code)
    if not match:
        return code
    kept = code[: match.start()]
    return kept + re.sub(r"[^\n]", "", code[match.start() :])


def is_example(relative: str) -> bool:
    return bool(re.search(r"(?:^|/)examples/", relative))


def test_region_start(relative: str, text: str) -> int | None:
    """Offset where test code starts, or None for production/example/wolf-tools files."""
    if is_example(relative) or relative.startswith("crates/wolf-tools/"):
        return None
    if is_test_path(relative):
        return 0
    match = TEST_MODULE.search(text)
    return match.start() if match else None


def check_fixture_paths(relative: str, text: str) -> list[Violation]:
    """The `fixture-path` rule: no string literal of test code names live data."""
    if relative in FIXTURE_PATH_ALLOWED:
        return []
    start = test_region_start(relative, text)
    if start is None:
        return []
    live = live_path_pattern()
    lines = text.split("\n")
    violations: list[Violation] = []
    for match in RUST_TOKEN.finditer(text):
        if match.lastgroup not in ("str", "raw") or match.start() < start:
            continue
        literal = match.group(0)
        number = text.count("\n", 0, match.start()) + 1
        if RULE_FIXTURE in allowed_rules(lines, number):
            continue
        if TARGETS_PATH.search(literal):
            what = "names `.targets/` directly; read `fixtures::path(\"<role>/...\")`"
        elif live.search(literal.strip("\"")):
            what = "names a live game folder or alias; read the frozen role through `fixtures`"
        elif ROLE_SAVE.search(literal.strip("\"")):
            what = "a fixture role holds no live `Save/` folder; use its golden captures"
        else:
            continue
        violations.append(Violation(relative, number, RULE_FIXTURE, f"{what}: {literal[:80]}"))
    return violations


def frontend_of(relative: str) -> str | None:
    parts = relative.split("/")
    if len(parts) > 2 and parts[0] == "crates" and parts[1] in FRONTENDS and parts[2] == "src":
        return parts[1]
    return None


def check_rust(relative: str, text: str) -> list[Violation]:
    lines = text.split("\n")
    code, comments = split_rust(text)
    violations = check_comment_hygiene(relative, comments, lines)
    violations.extend(check_fixture_paths(relative, text))

    if frontend_of(relative) and not is_test_path(relative):
        for number, line in enumerate(production_part(code).split("\n"), start=1):
            for pattern, what in FRONTEND_PATTERNS:
                if pattern.search(line) and RULE_FRONTEND not in allowed_rules(lines, number):
                    violations.append(
                        Violation(
                            relative,
                            number,
                            RULE_FRONTEND,
                            f"frontend code {what}; move it to wolf-core",
                        )
                    )
                    break
            if any(p.search(line) for p in REGISTRY_PATTERNS) and RULE_REGISTRY not in allowed_rules(
                lines, number
            ):
                violations.append(
                    Violation(
                        relative,
                        number,
                        RULE_REGISTRY,
                        "frontend builds its own container registry; "
                        "use wolf_plugin::container_registry()",
                    )
                )
    return violations


def check_prose(relative: str, text: str) -> list[Violation]:
    """Markdown and TOML under crates/tools/fuzz: prose or `#` comments."""
    lines = text.split("\n")
    toml = relative.endswith(".toml")
    entries = [
        (number, line.partition("#")[2] if toml else line)
        for number, line in enumerate(lines, start=1)
    ]
    return check_comment_hygiene(relative, entries, lines)


def check_python(relative: str, text: str) -> list[Violation]:
    lines = text.split("\n")
    entries = extract_python_comments_and_docstrings(text)
    return check_comment_hygiene(relative, entries, lines)


def check_script_or_justfile(relative: str, text: str) -> list[Violation]:
    lines = text.split("\n")
    entries = extract_hash_comments(text, powershell=relative.endswith(".ps1"))
    return check_comment_hygiene(relative, entries, lines)


def check_js(relative: str, text: str) -> list[Violation]:
    lines = text.split("\n")
    entries = extract_js_comments(text)
    return check_comment_hygiene(relative, entries, lines)


SOURCE_CHECKERS = {
    ".rs": check_rust,
    ".slint": check_rust,
    ".md": check_prose,
    ".toml": check_prose,
    ".py": check_python,
    ".sh": check_script_or_justfile,
    ".ps1": check_script_or_justfile,
    ".js": check_js,
}
SKIPPED_DIRS = {"target", "node_modules", "pkg", ".git", "__pycache__"}


def iter_files(paths: list[Path]):
    for path in paths:
        if path.is_dir():
            for child in sorted(path.rglob("*")):
                if child.is_file() and not SKIPPED_DIRS.intersection(child.parts):
                    yield child
        elif path.is_file():
            yield path


def relative_to_root(path: Path) -> str:
    try:
        return path.resolve().relative_to(ROOT).as_posix()
    except ValueError:
        return path.as_posix()


def is_governed(relative: str) -> bool:
    if relative in SELF_EXEMPT_FILES:
        return False
    if relative.startswith(("crates/", "fuzz/")) or relative == "justfile":
        return True
    if relative.startswith("tools/"):
        tracked = tracked_tool_files(ROOT)
        return tracked is None or relative in tracked
    return False


def lint(paths: list[Path]) -> list[Violation]:
    violations: list[Violation] = []
    for path in iter_files(paths):
        relative = relative_to_root(path)
        if not is_governed(relative):
            continue
        checker = check_script_or_justfile if path.name == "justfile" else SOURCE_CHECKERS.get(path.suffix)
        if checker is None:
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        violations.extend(checker(relative, text))
    return violations


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="EASYWolf architectural & comment boundary linter.")
    parser.add_argument(
        "paths",
        nargs="*",
        type=Path,
        help="files or folders (default: crates/ fuzz/ tools/ justfile)",
    )
    parser.add_argument("--list", action="store_true", help="print the rules and exit")
    args = parser.parse_args(argv)

    if args.list:
        for name, summary in RULES.items():
            print(f"{name:18} {summary}")
        return 0

    targets = args.paths or [p for p in (CRATES, FUZZ, TOOLS, JUSTFILE) if p.exists()]
    missing = [str(path) for path in targets if not path.exists()]
    if missing:
        print("no such path: " + ", ".join(missing), file=sys.stderr)
        return 2

    violations = lint(targets)
    for violation in violations:
        print(violation)
    if violations:
        print(f"\n{len(violations)} boundary violation(s).", file=sys.stderr)
        return 1
    print("lint_boundaries: clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
