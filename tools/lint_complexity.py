#!/usr/bin/env python3
"""
tools/lint_complexity.py

Complexity and file-size linter for the Rust sources of the workspace. It checks what
clippy does not (or does differently) on the production code of every `crates/*/src`
tree, `wolf-android` included:

  file-loc     A source file holds at most MAX_FILE_LOC production lines: lines that
               are neither blank nor comment-only, outside the test code. A file that
               grows past it is split into a directory of cohesive submodules.

  cognitive    A function's Sonar cognitive complexity is at most MAX_COGNITIVE:
               +1 for each `if`, `match`, `for`, `while`, `loop` plus one per level of
               nesting it sits in, +1 for `else` / `else if`, +1 for each run of like
               `&&` / `||` operators, +1 for a labelled `break` / `continue`. Closures
               and the bodies of the structures above add a nesting level.

  cyclomatic   A function's McCabe cyclomatic complexity is at most MAX_CYCLOMATIC:
               1, +1 for each `if`, `while`, `for`, each `&&` / `||`, and n-1 for a
               `match` of n arms. The `?` operator is not counted.

The offline tools (`crates/wolf-tools`) are held to the file limit only; their functions are
not measured against the two complexity limits.

Test code is left out: a file named `tests.rs` or `*_tests.rs`, a module declared under
`#[cfg(test)]` (with its whole subtree), and any item carrying a `cfg` attribute that
names `test` (`#[cfg(test)]`, `#[cfg(any(test, ...))]`, but not `#[cfg(not(test))]`).
A nested `fn` is measured on its own and left out of its parent.

A function that is a flat 1:1 table (an opcode dispatch, a key-code name lookup) may opt
out of the two function rules with, among its attributes or on the lines right above:

    // lint-complexity: allow(reason = "flat key-code name table")

or with `#[allow(clippy::cognitive_complexity, reason = "...")]`. The reason is required.

Run it from anywhere:

    python3 tools/lint_complexity.py            # check the whole workspace
    python3 tools/lint_complexity.py --top 20   # also list the 20 most complex functions
    python3 tools/lint_complexity.py PATH...    # check only these files or folders

Diagnostics read `file:line: fn name — cognitive=X, cyclomatic=Y, lines=Z`.
Exit status: 0 clean, 1 violations found, 2 usage error.
"""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# The offline tools: held to the file limit, not to the function limits.
TOOLS_SRC = ROOT / "crates" / "wolf-tools"

MAX_FILE_LOC = 1200
MAX_COGNITIVE = 25
MAX_CYCLOMATIC = 25

ALLOW_PRAGMA = re.compile(r"//\s*lint-complexity:\s*allow\(\s*reason\s*=\s*\"[^\"]+\"\s*\)")
ALLOW_CLIPPY = re.compile(r"clippy::cognitive_complexity")
REASON = re.compile(r"reason\s*=\s*\"[^\"]+\"")

# Tokens after which a `|` / `||` / `&&` cannot be a binary operator: they end no
# expression, so the operator starts a closure (or is a reference / pattern).
EXPR_END_KEYWORDS = {"self", "Self", "true", "false", "super", "crate"}
KEYWORDS = {
    "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "static", "struct", "trait", "type", "unsafe", "use", "where", "while",
    "yield", "box",
}


# --------------------------------------------------------------------------------------
# Tokenizer
# --------------------------------------------------------------------------------------


@dataclass
class Tok:
    kind: str  # "id", "lit", "life", "punct", "attr_open"
    text: str
    line: int


PUNCT3 = ("..=", "...", "<<=", ">>=")
PUNCT2 = ("=>", "->", "::", "&&", "||", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=",
          "%=", "^=", "&=", "|=", "<<", ">>", "..")


def tokenize(text: str) -> tuple[list[Tok], set[int]]:
    """Return the tokens and the set of line numbers that hold code (not only comments)."""
    toks: list[Tok] = []
    code_lines: set[int] = set()
    i, n, line = 0, len(text), 1

    def mark(start_line: int, end_line: int) -> None:
        code_lines.update(range(start_line, end_line + 1))

    while i < n:
        c = text[i]
        if c == "\n":
            line += 1
            i += 1
            continue
        if c in " \t\r":
            i += 1
            continue
        if text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            line += text.count("\n", i, j)
            i = j
            continue
        start_line = line
        # raw strings: r"..", r#".."#, br"..", cr".."
        m = re.compile(r"(?:b|c)?r(#*)\"").match(text, i)
        if m:
            close = '"' + m.group(1)
            j = text.find(close, m.end())
            j = n if j < 0 else j + len(close)
            line += text.count("\n", i, j)
            toks.append(Tok("lit", "<str>", start_line))
            mark(start_line, line)
            i = j
            continue
        if c == '"' or (c in "bc" and i + 1 < n and text[i + 1] == '"'):
            j = i + (1 if c == '"' else 2)
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            j += 1
            line += text.count("\n", i, j)
            toks.append(Tok("lit", "<str>", start_line))
            mark(start_line, line)
            i = j
            continue
        if c == "'" or (c == "b" and i + 1 < n and text[i + 1] == "'"):
            k = i + (1 if c == "'" else 2)
            # char literal: 'x', '\n', '\u{..}', or a lifetime / label: 'a
            m = re.compile(r"(\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'").match(text, k)
            if m:
                toks.append(Tok("lit", "<char>", line))
                code_lines.add(line)
                i = m.end()
                continue
            m = re.compile(r"[A-Za-z_][A-Za-z0-9_]*").match(text, k)
            if m and c == "'":
                toks.append(Tok("life", "'" + m.group(0), line))
                code_lines.add(line)
                i = m.end()
                continue
        if c.isalpha() or c == "_":
            m = re.compile(r"(?:r#)?[A-Za-z_][A-Za-z0-9_]*").match(text, i)
            assert m
            toks.append(Tok("id", m.group(0), line))
            code_lines.add(line)
            i = m.end()
            continue
        if c.isdigit():
            m = re.compile(r"[0-9][0-9A-Za-z_]*(?:\.[0-9][0-9A-Za-z_]*)?").match(text, i)
            assert m
            toks.append(Tok("lit", m.group(0), line))
            code_lines.add(line)
            i = m.end()
            continue
        code_lines.add(line)
        if c == "#" and text.startswith("[", i + 1) or text.startswith("#![", i):
            toks.append(Tok("attr_open", "#", line))
            i += 1
            continue
        for p in PUNCT3 + PUNCT2:
            if text.startswith(p, i):
                toks.append(Tok("punct", p, line))
                i += len(p)
                break
        else:
            toks.append(Tok("punct", c, line))
            i += 1
    return toks, code_lines


# --------------------------------------------------------------------------------------
# Item scanning
# --------------------------------------------------------------------------------------

OPEN = {"(": ")", "[": "]", "{": "}"}
ITEM_KINDS = {"impl", "trait", "mod", "struct", "enum", "union", "fn", "const", "static", "type",
              "use", "extern", "macro_rules"}
CLOSE = {")", "]", "}"}


def match_close(toks: list[Tok], i: int) -> int:
    """Index of the delimiter closing the one at `i`."""
    depth = 0
    for j in range(i, len(toks)):
        t = toks[j].text
        if toks[j].kind != "punct":
            continue
        if t in OPEN:
            depth += 1
        elif t in CLOSE:
            depth -= 1
            if depth == 0:
                return j
    return len(toks) - 1


def attribute_is_test_cfg(attr: list[Tok]) -> bool:
    words = [t.text for t in attr]
    if not words or words[0] != "cfg":
        return False
    for k, w in enumerate(words):
        if w == "test":
            if k >= 2 and words[k - 1] == "(" and words[k - 2] == "not":
                continue
            return True
    return False


@dataclass
class Function:
    name: str
    line: int
    end_line: int
    cognitive: int = 0
    cyclomatic: int = 1
    exempt: bool = False


@dataclass
class FileReport:
    path: Path
    prod_loc: int = 0
    functions: list[Function] = field(default_factory=list)


class Analyzer:
    def __init__(self, text: str):
        self.text = text
        self.lines = text.split("\n")
        self.toks, self.code_lines = tokenize(text)
        self.test_lines: set[int] = set()
        self.functions: list[Function] = []

    # ---- attributes -------------------------------------------------------------------

    def read_attrs(self, i: int) -> tuple[int, list[list[Tok]]]:
        """Skip the outer attributes starting at `i`; return the next index and their bodies."""
        attrs = []
        toks = self.toks
        while i < len(toks) and toks[i].kind == "attr_open":
            j = i + 1
            if j < len(toks) and toks[j].text == "!":
                j += 1
            end = match_close(toks, j)
            attrs.append(toks[j + 1:end])
            i = end + 1
        return i, attrs

    def exempt(self, attrs: list[list[Tok]], first_line: int) -> bool:
        for a in attrs:
            words = [t.text for t in a]
            if words and words[0] == "allow" and "cognitive_complexity" in words:
                return True
        # pragma comments among the attributes or on the lines right above
        k = first_line - 2
        while k >= 0:
            s = self.lines[k].strip()
            if ALLOW_PRAGMA.search(s):
                return True
            if s.startswith(("//", "#[", "#!")) or s.endswith(")]") or s == "":
                if s == "":
                    break
                k -= 1
                continue
            break
        return False

    # ---- top level walk ---------------------------------------------------------------

    def run(self) -> None:
        self.walk_items(0, len(self.toks))

    def walk_items(self, i: int, end: int) -> None:
        """Walk the items between `i` and `end` (a module or impl body)."""
        toks = self.toks
        while i < end:
            start = i
            i, attrs = self.read_attrs(i)
            if i >= end:
                break
            test = any(attribute_is_test_cfg(a) for a in attrs)
            # find the extent of this item: up to a `;` or a `{...}` at depth 0
            j = i
            fn_at = None
            body_open = None
            while j < end:
                t = toks[j]
                if t.kind == "punct" and t.text in ("(", "["):
                    j = match_close(toks, j) + 1
                    continue
                if t.kind == "id" and t.text == "fn" and fn_at is None:
                    fn_at = j
                if t.kind == "punct" and t.text == ";":
                    break
                if t.kind == "punct" and t.text == "{":
                    body_open = j
                    break
                j += 1
            if body_open is None:
                item_end = j
            else:
                item_end = match_close(toks, body_open)
                # `struct S { .. }` is complete; `impl X { .. }` too. Expressions after a
                # brace at item level (const initialisers) end with `;`.
                if item_end + 1 < end and toks[item_end + 1].text == ";":
                    item_end += 1
            first_line = toks[start].line
            last_line = toks[min(item_end, len(toks) - 1)].line
            if test:
                self.test_lines.update(range(first_line, last_line + 1))
                i = item_end + 1
                continue
            words = [t.text for t in toks[i:body_open or j]]
            kind = next((w for w in words if w in ITEM_KINDS), None)
            if body_open is not None and kind != "macro_rules":
                if kind == "fn" and fn_at is not None:
                    name = toks[fn_at + 1].text if fn_at + 1 < len(toks) else "?"
                    func = Function(name, toks[fn_at].line, last_line)
                    func.exempt = self.exempt(attrs, first_line)
                    self.functions.append(func)
                    self.measure(func, body_open + 1, item_end)
                elif kind in ("impl", "trait", "mod", "extern"):
                    self.walk_items(body_open + 1, item_end)
            i = item_end + 1

    # ---- function measurement ---------------------------------------------------------

    def measure(self, func: Function, i: int, end: int) -> None:
        toks = self.toks
        # stack entries: (closing delimiter, whether it opened a nesting level)
        stack: list[tuple[str, bool]] = []
        pending: list[int] = []  # stack depths at which a control keyword waits for its `{`
        closure_expr: list[int] = []  # stack depths of expression-bodied closures
        last_logic: dict[int, str | None] = {}
        nesting = 0
        k = i
        while k < end:
            t = toks[k]
            depth = len(stack)
            if t.kind == "id":
                w = t.text
                prev = toks[k - 1].text if k > 0 else ""
                if w == "fn" and k + 1 < end and toks[k + 1].kind == "id":
                    # a nested fn: measure it alone and skip it here
                    k = self.nested_fn(k, end)
                    continue
                if w == "if":
                    # `else if` is counted once, on its `else`, with no nesting increment
                    if prev != "else":
                        func.cognitive += 1 + nesting
                    func.cyclomatic += 1
                    pending.append(depth)
                elif w == "else":
                    func.cognitive += 1
                    if k + 1 < end and toks[k + 1].text == "{":
                        pending.append(depth)
                elif w == "match":
                    func.cognitive += 1 + nesting
                    func.cyclomatic -= 1
                    pending.append(depth)
                elif w in ("for", "while"):
                    # `for<'a>` in a higher-ranked bound is not a loop
                    if not (w == "for" and k + 1 < end and toks[k + 1].text == "<"):
                        func.cognitive += 1 + nesting
                        func.cyclomatic += 1
                        pending.append(depth)
                elif w == "loop":
                    func.cognitive += 1 + nesting
                    pending.append(depth)
                elif w in ("break", "continue"):
                    if k + 1 < end and toks[k + 1].kind == "life":
                        func.cognitive += 1
            elif t.kind == "punct":
                p = t.text
                if p in OPEN:
                    adds = False
                    if p == "{" and pending and pending[-1] == depth:
                        pending.pop()
                        adds = True
                    stack.append((OPEN[p], adds))
                    if adds:
                        nesting += 1
                    last_logic[len(stack)] = None
                elif p in CLOSE:
                    if stack:
                        _, adds = stack.pop()
                        if adds:
                            nesting -= 1
                    last_logic.pop(depth, None)
                    while closure_expr and closure_expr[-1] > len(stack):
                        closure_expr.pop()
                        nesting -= 1
                    # a `)` or `]` ending a closure expression body
                    while closure_expr and closure_expr[-1] == len(stack) + 1:
                        closure_expr.pop()
                        nesting -= 1
                elif p in ("&&", "||") and self.binary(k):
                    func.cyclomatic += 1
                    if last_logic.get(depth) != p:
                        func.cognitive += 1
                        last_logic[depth] = p
                elif p in ("|", "||") and not self.binary(k):
                    # a closure: skip its parameters, nest its body
                    j = k + 1
                    if p == "|":
                        while j < end and not (toks[j].text == "|"):
                            if toks[j].text in OPEN:
                                j = match_close(toks, j)
                            j += 1
                        j += 1
                    if j < end and toks[j].text == "->":
                        while j < end and toks[j].text != "{":
                            j += 1
                    if j < end and toks[j].text == "{":
                        pending.append(depth)
                    else:
                        closure_expr.append(depth + 1)
                        nesting += 1
                    k = j
                    continue
                elif p in (";", ",", "=>"):
                    last_logic[depth] = None
                    if p == "=>":
                        func.cyclomatic += 1
                        # a match guard (`A if x =>`) has no body of its own
                        while pending and pending[-1] == depth:
                            pending.pop()
                    while closure_expr and closure_expr[-1] == depth + 1 and p != "=>":
                        closure_expr.pop()
                        nesting -= 1
            k += 1

    def binary(self, k: int) -> bool:
        """Whether the `|`, `||` or `&&` at `k` is a binary operator (follows an expression)."""
        if k == 0:
            return False
        prev = self.toks[k - 1]
        if prev.kind == "lit":
            return True
        if prev.kind == "id":
            return prev.text not in KEYWORDS or prev.text in EXPR_END_KEYWORDS
        return prev.text in (")", "]", "?", "}")

    def nested_fn(self, k: int, end: int) -> int:
        toks = self.toks
        j = k
        while j < end and toks[j].text not in ("{", ";"):
            if toks[j].text in ("(", "["):
                j = match_close(toks, j)
            j += 1
        if j >= end or toks[j].text == ";":
            return j + 1
        close = match_close(toks, j)
        func = Function(toks[k + 1].text, toks[k].line, toks[close].line)
        self.functions.append(func)
        self.measure(func, j + 1, close)
        return close + 1


# --------------------------------------------------------------------------------------
# Module tree: which files are test code
# --------------------------------------------------------------------------------------

MOD_DECL = re.compile(
    r"((?:#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
PATH_ATTR = re.compile(r"#\[path\s*=\s*\"([^\"]+)\"\]")
CFG_TEST = re.compile(r"#\[cfg\((?:test|any\([^\]]*\btest\b[^\]]*\)|all\([^\]]*\btest\b[^\]]*\))\)\]")


def strip_comments(text: str) -> str:
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    return re.sub(r"//[^\n]*", "", text)


def test_files(src_roots: list[Path]) -> set[Path]:
    """The files that are test code because a `#[cfg(test)] mod x;` declares them."""
    tests: set[Path] = set()
    for root in src_roots:
        for path in sorted(root.rglob("*.rs")):
            text = strip_comments(path.read_text(encoding="utf-8", errors="replace"))
            for m in MOD_DECL.finditer(text):
                attrs, name = m.group(1), m.group(2)
                if not CFG_TEST.search(attrs):
                    continue
                pm = PATH_ATTR.search(attrs)
                base = path.parent
                if path.name not in ("mod.rs", "lib.rs", "main.rs") and not pm:
                    base = path.parent / path.stem
                if pm:
                    target = (path.parent / pm.group(1)).resolve()
                    tests.add(target)
                    continue
                for cand in (base / f"{name}.rs", base / name / "mod.rs"):
                    if cand.exists():
                        tests.add(cand.resolve())
                sub = base / name
                if sub.is_dir():
                    tests.update(p.resolve() for p in sub.rglob("*.rs"))
    return tests


def is_test_file(path: Path, declared: set[Path]) -> bool:
    if path.name == "tests.rs" or path.name.endswith("_tests.rs"):
        return True
    if "src" in path.parts and "tests" in path.parts[path.parts.index("src") + 1:-1]:
        return True
    return path.resolve() in declared


def analyze(path: Path) -> FileReport:
    text = path.read_text(encoding="utf-8", errors="replace")
    a = Analyzer(text)
    a.run()
    report = FileReport(path)
    report.prod_loc = len(a.code_lines - a.test_lines)
    report.functions = a.functions
    return report


def collect(paths: list[Path]) -> list[Path]:
    files: list[Path] = []
    for p in paths:
        if p.is_file() and p.suffix == ".rs":
            files.append(p)
        elif p.is_dir():
            files.extend(sorted(p.rglob("*.rs")))
    return [f for f in files if "src" in f.parts and "target" not in f.parts]


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("paths", nargs="*", type=Path)
    ap.add_argument("--top", type=int, default=0, help="also list the N most complex functions")
    ap.add_argument("--loc", action="store_true", help="also list the production LOC of each file")
    args = ap.parse_args(argv)

    src_roots = sorted((ROOT / "crates").glob("*/src"))
    targets = collect([p.resolve() for p in args.paths] if args.paths else src_roots)
    if not targets:
        print("lint-complexity: no Rust sources found", file=sys.stderr)
        return 2
    declared = test_files(src_roots)

    violations: list[str] = []
    all_funcs: list[tuple[Path, Function]] = []
    loc_rows: list[tuple[int, Path]] = []
    for path in targets:
        if is_test_file(path, declared):
            continue
        rep = analyze(path)
        rel = path.relative_to(ROOT) if path.is_relative_to(ROOT) else path
        loc_rows.append((rep.prod_loc, rel))
        if rep.prod_loc > MAX_FILE_LOC:
            violations.append(
                f"{rel}:1: file — production LOC {rep.prod_loc} > {MAX_FILE_LOC}")
        tool = path.is_relative_to(TOOLS_SRC)
        for f in rep.functions:
            all_funcs.append((rel, f))
            if f.exempt or tool:
                continue
            if f.cognitive > MAX_COGNITIVE or f.cyclomatic > MAX_CYCLOMATIC:
                violations.append(
                    f"{rel}:{f.line}: fn {f.name} — cognitive={f.cognitive}, "
                    f"cyclomatic={f.cyclomatic}, lines={f.end_line - f.line + 1}")

    if args.loc:
        for loc, rel in sorted(loc_rows, reverse=True):
            print(f"{loc:6d}  {rel}")
    if args.top:
        print(f"-- top {args.top} functions by cognitive complexity --")
        ranked = sorted(all_funcs, key=lambda rf: (rf[1].cognitive, rf[1].cyclomatic),
                        reverse=True)
        for rel, f in ranked[:args.top]:
            mark = " (exempt)" if f.exempt else ""
            print(f"{rel}:{f.line}: fn {f.name} — cognitive={f.cognitive}, "
                  f"cyclomatic={f.cyclomatic}, lines={f.end_line - f.line + 1}{mark}")
    for v in violations:
        print(v)
    if violations:
        print(f"lint-complexity: {len(violations)} violation(s) "
              f"(limits: file LOC {MAX_FILE_LOC}, cognitive {MAX_COGNITIVE}, "
              f"cyclomatic {MAX_CYCLOMATIC})", file=sys.stderr)
        return 1
    print(f"lint-complexity: {len(targets)} file(s) clean", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
