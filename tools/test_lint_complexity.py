#!/usr/bin/env python3
"""
tools/test_lint_complexity.py

Tests for tools/lint_complexity.py: the cognitive and cyclomatic counts of small functions,
the production line count with the test code left out, the pragma opt-out, and the real
workspace being clean.
"""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import lint_complexity as lc  # noqa: E402


def functions(source: str) -> dict:
    analyzer = lc.Analyzer(source)
    analyzer.run()
    return {f.name: f for f in analyzer.functions}


class CountTest(unittest.TestCase):
    def test_a_straight_function_is_one_and_zero(self):
        f = functions("fn f(x: i32) -> i32 { x + 1 }")["f"]
        self.assertEqual((f.cognitive, f.cyclomatic), (0, 1))

    def test_nesting_adds_to_the_cognitive_count(self):
        f = functions(
            """
            fn f(v: &[i32]) {
                for x in v {          // +1
                    if *x > 0 {       // +2 (nesting 1)
                        while true {} // +3 (nesting 2)
                    }
                }
            }
            """
        )["f"]
        self.assertEqual(f.cognitive, 6)
        self.assertEqual(f.cyclomatic, 4)

    def test_else_and_else_if_cost_one_each(self):
        f = functions(
            """
            fn f(x: i32) -> i32 {
                if x > 0 { 1 } else if x < 0 { 2 } else { 3 }
            }
            """
        )["f"]
        # if +1, else +1 (its `if` free), else +1
        self.assertEqual(f.cognitive, 3)
        self.assertEqual(f.cyclomatic, 3)

    def test_a_run_of_like_operators_counts_once(self):
        f = functions("fn f(a: bool, b: bool, c: bool) -> bool { a && b && c || a }")["f"]
        # `&&` run +1, `||` +1; McCabe counts each operator
        self.assertEqual(f.cognitive, 2)
        self.assertEqual(f.cyclomatic, 4)

    def test_a_match_counts_its_arms_for_mccabe_only(self):
        f = functions(
            """
            fn f(x: u8) -> u8 {
                match x { 0 => 1, 1 => 2, 2 => 3, _ => 4 }
            }
            """
        )["f"]
        self.assertEqual(f.cognitive, 1)
        self.assertEqual(f.cyclomatic, 4)

    def test_a_match_guard_opens_no_nesting(self):
        f = functions(
            """
            fn f(x: Option<u8>) -> u8 {
                match x {
                    Some(n) if n > 2 => { if n > 9 { 1 } else { 2 } }
                    _ => 0,
                }
            }
            """
        )["f"]
        # match +1, guard if +2, inner if +2 (nesting 1: the match), else +1
        self.assertEqual(f.cognitive, 6)

    def test_references_and_closures_are_not_operators(self):
        f = functions(
            """
            fn f(v: &&[u8]) -> usize {
                v.iter().filter(|&&x| x > 0).count() + g(|| 1)
            }
            """
        )["f"]
        self.assertEqual(f.cyclomatic, 1)
        self.assertEqual(f.cognitive, 0)

    def test_a_closure_nests_what_it_holds(self):
        f = functions("fn f(v: &[u8]) { v.iter().for_each(|x| { if *x > 0 {} }); }")["f"]
        self.assertEqual(f.cognitive, 2)

    def test_a_nested_fn_is_measured_alone(self):
        found = functions(
            """
            fn outer() {
                fn inner(x: bool) { if x {} }
                inner(true);
            }
            """
        )
        self.assertEqual(found["outer"].cognitive, 0)
        self.assertEqual(found["inner"].cognitive, 1)

    def test_methods_of_impl_blocks_are_measured(self):
        found = functions("struct S; impl S { fn m(&self, x: bool) { if x {} } }")
        self.assertEqual(found["m"].cyclomatic, 2)

    def test_strings_and_chars_hide_their_contents(self):
        f = functions(
            r"""fn f() -> (&'static str, char) { ("if { && } match", '{') }"""
        )["f"]
        self.assertEqual((f.cognitive, f.cyclomatic), (0, 1))


class ExemptionTest(unittest.TestCase):
    def test_the_pragma_needs_a_reason(self):
        found = functions(
            """
            /// A table.
            // lint-complexity: allow(reason = "flat table")
            fn table() {}

            // lint-complexity: allow()
            fn bare() {}
            """
        )
        self.assertTrue(found["table"].exempt)
        self.assertFalse(found["bare"].exempt)

    def test_a_clippy_allow_exempts(self):
        found = functions(
            """
            #[allow(
                clippy::cognitive_complexity,
                reason = "flat"
            )]
            fn f() {}
            """
        )
        self.assertTrue(found["f"].exempt)


class LineCountTest(unittest.TestCase):
    def test_comments_blanks_and_test_modules_are_left_out(self):
        source = """//! Docs.

/// A function.
fn f() {
    // a comment
    let x = 1; /* inline */
}

#[cfg(test)]
mod tests {
    fn t() {}
}

#[cfg(any(test, feature = "x"))]
fn helper() {}

#[cfg(not(test))]
fn production() {}
"""
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "x.rs"
            path.write_text(source)
            report = lc.analyze(path)
        # fn f() {, let x = 1;, }, #[cfg(not(test))], fn production() {}
        self.assertEqual(report.prod_loc, 5)

    def test_files_of_test_modules_are_found(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "src"
            (src / "a").mkdir(parents=True)
            (src / "lib.rs").write_text("mod a;\n#[cfg(test)]\nmod checks;\n")
            (src / "checks.rs").write_text("fn t() {}\n")
            (src / "a" / "mod.rs").write_text('#[cfg(test)]\n#[path = "fixtures.rs"]\nmod f;\n')
            (src / "a" / "fixtures.rs").write_text("fn t() {}\n")
            declared = lc.test_files([src])
            self.assertIn((src / "checks.rs").resolve(), declared)
            self.assertIn((src / "a" / "fixtures.rs").resolve(), declared)
            self.assertFalse(lc.is_test_file(src / "a" / "mod.rs", declared))
            self.assertTrue(lc.is_test_file(src / "a" / "tests.rs", declared))


class ToolsTest(unittest.TestCase):
    """The offline tools answer to the file limit and to neither function limit."""

    def lint(self, text: str) -> int:
        with tempfile.TemporaryDirectory() as tmp:
            tools = Path(tmp).resolve() / "wolf-tools"
            path = tools / "src" / "bin" / "tool.rs"
            path.parent.mkdir(parents=True)
            path.write_text(text)
            with mock.patch.object(lc, "TOOLS_SRC", tools):
                return lc.main([str(path)])

    def test_a_tool_over_the_file_limit_fails(self):
        self.assertEqual(self.lint("const A: u8 = 0;\n" * (lc.MAX_FILE_LOC + 1)), 1)

    def test_a_tool_function_is_not_measured(self):
        branches = "    if a {}\n" * (lc.MAX_CYCLOMATIC + 1)
        self.assertEqual(self.lint(f"fn f(a: bool) {{\n{branches}}}\n"), 0)


class WorkspaceTest(unittest.TestCase):
    def test_the_workspace_is_clean(self):
        self.assertEqual(lc.main([]), 0)


if __name__ == "__main__":
    unittest.main()
