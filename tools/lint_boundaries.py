#!/usr/bin/env python3
"""
tools/lint_boundaries.py

Architectural boundary linter. It checks three rules the type system cannot:

  frontend-logic   The platform frontends (wolf-desktop, wolf-android, wolf-web) only
                   present: windows, input, audio output, pixels. Gameplay belongs to
                   wolf-core. A frontend's production code does not decode event
                   commands, run opcodes or do variable-store arithmetic.

  disassembly-ref  Comments, documentation and manifests under crates/ do not quote
                   load addresses or decompiler names (0x0041a200, FUN_0041a200,
                   DAT_..., LAB_..., sub_...). Behavior is described in words and in
                   the clean-room specifications, never by pointing into a binary.

  fixture-path     Tests read the reference-game data only from the frozen fixtures
                   (`fixtures::path("<role>/...")`, see tools/freeze_fixtures.py). A test path
                   does not name `.targets/` or a live game folder or one of its aliases
                   (`wolf_game`, `v200`, `owner_saves`, ... as listed in tools/fixtures.toml):
                   a game run rewrites the `Save/` of a live folder and an alias can be
                   pointed at another game, and either would change a test result. The
                   examples (tools that run the games on purpose) are exempt, and a few
                   files are allowed with a reason in FIXTURE_PATH_ALLOWED.

Run it from anywhere:

    python3 tools/lint_boundaries.py            # check the whole workspace
    python3 tools/lint_boundaries.py --list     # print the rules and exit
    python3 tools/lint_boundaries.py PATH...    # check only these files or folders

A line may opt out of one rule where the match is not what the rule is after (a
colour constant in a comment, say) by carrying, on itself or on the line above:

    // lint-boundaries: allow(disassembly-ref)

Exit status: 0 clean, 1 violations found, 2 usage error.
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"

FRONTENDS = ("wolf-desktop", "wolf-android", "wolf-web")

RULE_FRONTEND = "frontend-logic"
RULE_DISASSEMBLY = "disassembly-ref"
RULE_FIXTURE = "fixture-path"
RULES = {
    RULE_FRONTEND: "no gameplay logic (opcodes, event commands, variable-store math) in "
    + ", ".join(FRONTENDS),
    RULE_DISASSEMBLY: "no raw disassembly load addresses or decompiler names in crates/*",
    RULE_FIXTURE: "tests read frozen fixtures, never `.targets/` or a live game folder or alias",
}

# Files whose tests may name `.targets/` or a live folder, and why. Nothing else may.
FIXTURE_PATH_ALLOWED = {
    "crates/wolf-parsers/tests/it/player_only_surface_test.rs": (
        "reads only the names of the folders of .targets/ (to find the game titles the sources "
        "must not carry), never a file of a game"
    ),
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

# Load addresses of the original binary (the image sits at 0x00400000 and ends well
# before 0x00C00000) and the names a decompiler gives to what it finds there. A colour
# such as 0x00FF_0000 is outside the range on purpose.
ADDRESS = re.compile(
    r"""
    \b0x00[4-9A-Ba-b][0-9A-Fa-f_]{5,}\b        # 0x0041a200, 0x0041_a200
    | \b(?:FUN|DAT|LAB|PTR|SUB|UNK|thunk_FUN)_[0-9A-Fa-f]{5,}\b  # Ghidra names
    | \bsub_[0-9A-Fa-f]{5,}\b                  # IDA names
    """,
    re.VERBOSE,
)

ALLOW = re.compile(r"lint-boundaries:\s*allow\(([a-z-]+(?:\s*,\s*[a-z-]+)*)\)")

# Comments, string literals and character literals of Rust (and Slint) source, in one
# pass so that a `//` inside a string is not a comment. A lifetime (`'a`) has no closing
# quote and so does not match the character literal.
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


def live_folders() -> tuple[str, ...]:
    """The live folders of `.targets/` and their aliases (tools/fixtures.toml)."""
    config = ROOT / "tools" / "fixtures.toml"
    data = tomllib.loads(config.read_text(encoding="utf-8"))
    return tuple(data.get("live", {}).get("folders", ()))


def live_path_pattern() -> re.Pattern[str]:
    names = "|".join(re.escape(name) for name in sorted(live_folders(), key=len, reverse=True))
    # A live folder is the first part of a path (below `.targets`); `<role>/v200` is a frozen
    # role's own `v200` folder.
    return re.compile(rf"^(?:\.\.[/\\])*(?:{names})[/\\]")


# A string literal that is a path into the live data: through `.targets`, but not its `fixtures`
# folder, or through a live folder name, or a sample game's `Save/` below a fixture role (a frozen
# sample holds no `Save/`; a game run writes one).
TARGETS_PATH = re.compile(r"""\.targets(?![\w.-])(?![/\\]fixtures(?:[/\\"#]|$))""")
ROLE_SAVE = re.compile(r"^sample_[\w.-]*[/\\]Save[/\\]")

TEST_FILE = re.compile(r"(?:^|/)(?:tests?|benches|examples)/|(?:^|/)(?:tests|[a-z_]+_tests?)\.rs$")
TEST_MODULE = re.compile(r"^\s*#\[cfg\(test\)\]", re.MULTILINE)


@dataclass(frozen=True)
class Violation:
    path: str
    line: int
    rule: str
    message: str

    def __str__(self) -> str:
        return f"{self.path}:{self.line}: [{self.rule}] {self.message}"


def split_rust(text: str) -> tuple[str, list[tuple[int, str]]]:
    """Returns `text` with comments and literals blanked out (newlines kept, so line
    numbers hold) and the comments as `(line, text)`, one entry per line of comment."""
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


def allowed_rules(lines: list[str], number: int) -> set[str]:
    """The rules line `number` (1-based) opts out of, on itself or the line above."""
    rules: set[str] = set()
    for index in (number - 1, number - 2):
        if 0 <= index < len(lines):
            for found in ALLOW.finditer(lines[index]):
                rules.update(part.strip() for part in found.group(1).split(","))
    return rules


def is_test_path(relative: str) -> bool:
    return bool(TEST_FILE.search(relative))


def production_part(code: str) -> str:
    """Code up to the file's `#[cfg(test)]` module, whose lines are blanked to keep
    line numbers. Test modules close a Rust file by convention."""
    match = TEST_MODULE.search(code)
    if not match:
        return code
    kept = code[: match.start()]
    return kept + re.sub(r"[^\n]", "", code[match.start() :])


def is_example(relative: str) -> bool:
    return bool(re.search(r"(?:^|/)examples/", relative))


def test_region_start(relative: str, text: str) -> int | None:
    """Where the test code of a Rust file starts, as an offset into `text`: 0 for a file of
    tests, the `#[cfg(test)]` of a source file that has one, None where there is none. The
    examples and `crates/wolf-tools/` are tools that run the games on purpose and are not test code."""
    if is_example(relative) or relative.startswith("crates/wolf-tools/"):
        return None
    if is_test_path(relative):
        return 0
    match = TEST_MODULE.search(text)
    return match.start() if match else None


def check_fixture_paths(relative: str, text: str) -> list[Violation]:
    """The `fixture-path` rule: no string literal of test code names the live data."""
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
            what = "a fixture role holds no live `Save/` folder; use its goldens or the owner saves"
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
    violations: list[Violation] = []
    lines = text.split("\n")
    code, comments = split_rust(text)

    for number, comment in comments:
        if ADDRESS.search(comment) and RULE_DISASSEMBLY not in allowed_rules(lines, number):
            violations.append(
                Violation(
                    relative,
                    number,
                    RULE_DISASSEMBLY,
                    "comment quotes a load address or decompiler name: "
                    + ADDRESS.search(comment).group(0),
                )
            )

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
    return violations


def check_prose(relative: str, text: str) -> list[Violation]:
    """Markdown and TOML under crates/: every line is documentation (TOML: comments)."""
    violations: list[Violation] = []
    lines = text.split("\n")
    toml = relative.endswith(".toml")
    for number, line in enumerate(lines, start=1):
        subject = line.partition("#")[2] if toml else line
        found = ADDRESS.search(subject)
        if found and RULE_DISASSEMBLY not in allowed_rules(lines, number):
            violations.append(
                Violation(
                    relative,
                    number,
                    RULE_DISASSEMBLY,
                    "documentation quotes a load address or decompiler name: " + found.group(0),
                )
            )
    return violations


SOURCE_SUFFIXES = {".rs": check_rust, ".slint": check_rust, ".md": check_prose, ".toml": check_prose}
SKIPPED_DIRS = {"target", "node_modules", "pkg", ".git"}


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


def lint(paths: list[Path]) -> list[Violation]:
    violations: list[Violation] = []
    for path in iter_files(paths):
        checker = SOURCE_SUFFIXES.get(path.suffix)
        if checker is None:
            continue
        relative = relative_to_root(path)
        if not relative.startswith("crates/"):
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        violations.extend(checker(relative, text))
    return violations


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="EASYWolf architectural boundary linter.")
    parser.add_argument("paths", nargs="*", type=Path, help="files or folders (default: crates/)")
    parser.add_argument("--list", action="store_true", help="print the rules and exit")
    args = parser.parse_args(argv)

    if args.list:
        for name, summary in RULES.items():
            print(f"{name:16} {summary}")
        return 0

    targets = args.paths or [CRATES]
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
