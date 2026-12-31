#!/usr/bin/env python3
"""
tools/test_lint_boundaries.py

Tests for tools/lint_boundaries.py: each rule must fire on a violation, stay quiet on
the look-alikes it must not flag, and the real workspace must be clean.
"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import lint_boundaries as lb  # noqa: E402


def rules_of(relative: str, text: str) -> list[str]:
    checker = lb.check_prose if relative.endswith((".md", ".toml")) else lb.check_rust
    return [v.rule for v in checker(relative, text)]


FRONTEND_FILE = "crates/wolf-desktop/src/engine/mod.rs"
CORE_FILE = "crates/wolf-core/src/interpreter/mod.rs"


class DisassemblyReferenceTest(unittest.TestCase):
    def test_a_load_address_in_a_comment_is_flagged(self):
        for comment in (
            "// the loop at 0x0041a200 reads the flag",
            "/// see 0x0041_a200",
            "//! decoded at 0x00A1B2C3",
            "/* FUN_0041a200 does this */",
            "// DAT_004a1b20 holds the table",
            "// sub_41A200 (IDA)",
            "// LAB_0041a2f4",
        ):
            with self.subTest(comment=comment):
                self.assertEqual(rules_of(CORE_FILE, comment + "\nfn f() {}\n"), [lb.RULE_DISASSEMBLY])

    def test_colours_masks_and_code_constants_are_not_flagged(self):
        source = (
            "// the mask 0x00FF_FFFF keeps the colour\n"
            "// ids from 0x0001D4C0\n"
            "const A: u32 = 0x0041_a200;\n"
            'const S: &str = "FUN_0041a200 in a string";\n'
            "fn f() { let _ = 0x004000; }\n"
        )
        self.assertEqual(rules_of(CORE_FILE, source), [])

    def test_the_opt_out_pragma_silences_one_rule_on_that_line_or_the_next(self):
        same = "// 0x0041a200 // lint-boundaries: allow(disassembly-ref)\n"
        above = "// lint-boundaries: allow(disassembly-ref)\n// 0x0041a200\n"
        for source in (same, above):
            with self.subTest(source=source):
                self.assertEqual(rules_of(CORE_FILE, source), [])
        other = "// lint-boundaries: allow(frontend-logic)\n// 0x0041a200\n"
        self.assertEqual(rules_of(CORE_FILE, other), [lb.RULE_DISASSEMBLY])

    def test_markdown_and_toml_are_checked_as_documentation(self):
        self.assertEqual(
            rules_of("crates/wolf-core/README.md", "Reads FUN_0041a200.\n"),
            [lb.RULE_DISASSEMBLY],
        )
        self.assertEqual(
            rules_of("crates/wolf-core/Cargo.toml", "# 0x0041a200\nname = \"x\"\n"),
            [lb.RULE_DISASSEMBLY],
        )
        self.assertEqual(rules_of("crates/wolf-core/Cargo.toml", 'version = "0x0041a200"\n'), [])

    def test_the_line_of_a_violation_is_reported(self):
        source = "fn a() {}\n\n/// docs\n// 0x0041a200\nfn b() {}\n"
        (violation,) = lb.check_rust(CORE_FILE, source)
        self.assertEqual(violation.line, 4)


class FrontendRegistryTest(unittest.TestCase):
    def test_a_frontend_registry_not_from_the_plugin_crate_is_flagged(self):
        for code in (
            "stream_game_with(url, total_archive_size, Rc::default()).await",
            "let registry = ContainerRegistry::builtin();",
            "run(app, ContainerRegistry::default())",
        ):
            with self.subTest(code=code):
                self.assertEqual(rules_of(FRONTEND_FILE, code + "\n"), [lb.RULE_REGISTRY])

    def test_the_plugin_crate_registry_and_test_code_are_fine(self):
        self.assertEqual(rules_of(FRONTEND_FILE, "run(app, wolf_plugin::container_registry())\n"), [])
        self.assertEqual(rules_of(CORE_FILE, "let r = ContainerRegistry::builtin();\n"), [])
        test = "#[cfg(test)]\nmod tests {\n    fn f() { let r = ContainerRegistry::builtin(); }\n}\n"
        self.assertEqual(rules_of(FRONTEND_FILE, test), [])


class FrontendLogicTest(unittest.TestCase):
    def test_gameplay_in_a_frontend_is_flagged(self):
        for code in (
            "use wolf_parsers::EventCommand;",
            "match cmd.command_type { 101 => show(), _ => {} }",
            "fn run_opcode(op: u32) {}",
            "let v: VariableStore = make();",
            "world.set_variable(5, 1);",
            "use wolf_core::interpreter::Interpreter;",
            "use wolf_parsers::command::RouteCommand;",
        ):
            with self.subTest(code=code):
                self.assertEqual(rules_of(FRONTEND_FILE, code + "\n"), [lb.RULE_FRONTEND])

    def test_every_frontend_is_covered(self):
        for crate in lb.FRONTENDS:
            with self.subTest(crate=crate):
                self.assertEqual(
                    rules_of(f"crates/{crate}/src/lib.rs", "fn f() { let _ = EventCommand; }\n"),
                    [lb.RULE_FRONTEND],
                )

    def test_the_same_code_is_fine_in_core_and_in_a_frontend_test(self):
        code = "use wolf_parsers::EventCommand;\n"
        self.assertEqual(rules_of(CORE_FILE, code), [])
        self.assertEqual(rules_of("crates/wolf-desktop/src/engine/tests.rs", code), [])
        self.assertEqual(rules_of("crates/wolf-desktop/tests/play.rs", code), [])
        self.assertEqual(rules_of("crates/wolf-web/src/save_tests.rs", code), [])

    def test_an_inline_test_module_is_not_production_code(self):
        source = "fn present() {}\n\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = EventCommand; }\n}\n"
        self.assertEqual(rules_of(FRONTEND_FILE, source), [])
        before = "fn f() { let _ = EventCommand; }\n#[cfg(test)]\nmod tests {}\n"
        self.assertEqual(rules_of(FRONTEND_FILE, before), [lb.RULE_FRONTEND])

    def test_comments_strings_and_longer_identifiers_are_not_flagged(self):
        source = (
            "// the opcode table lives in wolf-core\n"
            "/// An EventCommand is decoded there.\n"
            'let s = "opcode";\n'
            "let t = r#\"EventCommand\"#;\n"
            "let operand_total = 3;\n"
            "let c = 'x'; let r: &'static str = \"\";\n"
        )
        self.assertEqual(rules_of(FRONTEND_FILE, source), [])

    def test_a_block_comment_and_a_literal_keep_line_numbers_straight(self):
        source = "/* one\ntwo\nthree */\nlet s = \"a\nb\";\nlet _ = EventCommand;\n"
        (violation,) = lb.check_rust(FRONTEND_FILE, source)
        self.assertEqual(violation.line, 6)

    def test_the_pragma_silences_the_frontend_rule(self):
        source = "// lint-boundaries: allow(frontend-logic)\nlet _ = EventCommand;\n"
        self.assertEqual(rules_of(FRONTEND_FILE, source), [])


class FixturePathTest(unittest.TestCase):
    TEST_FILE = "crates/wolf-host/tests/it/example_test.rs"

    def flagged(self, literal: str, relative: str = TEST_FILE) -> list[str]:
        source = f"#[test]\nfn t() {{\n    let _ = {literal};\n}}\n"
        return rules_of(relative, source)

    def test_a_path_through_targets_is_flagged(self):
        for literal in (
            '"../../.targets/some_game/Data"',
            '".targets/anything"',
            'Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/v200/Data")',
        ):
            with self.subTest(literal=literal):
                self.assertEqual(self.flagged(literal), [lb.RULE_FIXTURE])

    def test_a_live_folder_or_alias_is_flagged(self):
        for literal in ('"wolf_game/Save/System.sav"', '"../wolf_game_v3/Data"', '"v200/Data"'):
            with self.subTest(literal=literal):
                self.assertEqual(self.flagged(literal), [lb.RULE_FIXTURE])

    def test_a_save_folder_under_a_fixture_role_is_flagged(self):
        self.assertEqual(self.flagged('"sample_ja/Save/System.sav"'), [lb.RULE_FIXTURE])
        self.assertEqual(self.flagged('"sample_en/Save/SaveData01.sav"'), [lb.RULE_FIXTURE])

    def test_the_fixtures_folder_and_its_roles_are_fine(self):
        for literal in (
            '"../../.targets/fixtures"',
            '"sample_ja/Data/BasicData/Game.dat"',
            '"sample_en/Data/MapData/TitleMap.mps"',
            '"owner_v200/Save"',
        ):
            with self.subTest(literal=literal):
                self.assertEqual(self.flagged(literal), [])

    def test_production_code_and_comments_are_not_checked(self):
        production = 'fn f() -> &\'static str { "../../.targets/v200" }\n'
        self.assertEqual(rules_of("crates/wolf-host/src/mem_budget.rs", production), [])
        comment = "#[test]\nfn t() {}\n// reads v200/Data in a comment\n"
        self.assertEqual(rules_of(self.TEST_FILE, comment), [])
        comment_targets = "#[test]\nfn t() {}\n// reads .targets/v200 in the past\n"
        self.assertNotIn(lb.RULE_FIXTURE, rules_of(self.TEST_FILE, comment_targets))

    def test_the_pragma_and_the_allow_list_silence_the_rule(self):
        source = '#[test]\nfn t() {\n    // lint-boundaries: allow(fixture-path)\n    let _ = ".targets/x";\n}\n'
        self.assertEqual(rules_of(self.TEST_FILE, source), [])
        for allowed in lb.FIXTURE_PATH_ALLOWED:
            with self.subTest(allowed=allowed):
                self.assertEqual(self.flagged('".targets/x"', allowed), [])


class CommentHygieneTest(unittest.TestCase):
    def test_binary_internals_are_flagged_but_file_format_bytes_are_allowed(self):
        for bad in (
            "// Game.exe reads [eax+0x8] from arguments",
            "/// reads [pic+0x460] at startup",
            "// mov DWORD PTR [esi+0xb4c], 5",
            "// uses __thiscall in ECX",
        ):
            with self.subTest(bad=bad):
                self.assertEqual(rules_of(CORE_FILE, bad + "\nfn f() {}\n"), [lb.RULE_DISASSEMBLY])

        for ok in (
            "// On-disk footer byte 0x6F precedes CDB records.",
            "// Magic bytes b\"W\\0\\0OL\\0FM\\0\" at offset 0x01; Game.exe writes 0x9E.",
            "// buf[i + 0x10] stays bounds-checked.",
        ):
            with self.subTest(ok=ok):
                self.assertEqual(rules_of(CORE_FILE, ok + "\nfn f() {}\n"), [])

    def test_private_re_terms_milestones_and_workflow_jargon_are_flagged(self):
        ev = "#" + "E-123"
        self.assertEqual(
            rules_of(CORE_FILE, f"// Verified via Ghidra ({ev}).\n"),
            [lb.RULE_RE_TERM],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// Reuses REA notes.\n"),
            [lb.RULE_RE_TERM],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// Added in Milestone 17.8e (Wave 3).\n"),
            [lb.RULE_META_REF],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// 2026-11-30 torture run fix\n"),
            [lb.RULE_WORKFLOW_JARGON],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// The owner drops the presenter on suspend.\n"),
            [],
        )

    def test_out_of_repo_docs_and_private_targets_are_flagged(self):
        for bad in (
            "// See docs/spec/vm.md for opcode details.",
            "// Spec native_click_move_trace.md section 12.4.",
            "// Logged in STATUS.md",
        ):
            with self.subTest(bad=bad):
                self.assertEqual(rules_of(CORE_FILE, bad + "\n"), [lb.RULE_OUT_OF_REPO_DOC])

        self.assertEqual(
            rules_of(CORE_FILE, "// Public format docs live in README.md and formats_saves.md.\n"),
            [],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// Reads .targets/owner_saves/v200.\n"),
            [lb.RULE_PRIVATE_TARGET],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// Reads .targets/fixtures/sample_ja.\n"),
            [],
        )

    def test_python_scripts_and_justfile_are_checked_too(self):
        py_bad = '"""Module."""\n# See docs/spec/foo.md\ns = "docs/spec/in_string.md"\n'
        self.assertEqual(
            [v.rule for v in lb.check_python("tools/custom.py", py_bad)],
            [lb.RULE_OUT_OF_REPO_DOC],
        )
        just_bad = "[doc('Audit .targets/woditor_games corpus')]\naudit:\n    echo hi\n"
        self.assertEqual(
            [v.rule for v in lb.check_script_or_justfile("justfile", just_bad)],
            [lb.RULE_PRIVATE_TARGET],
        )

    def test_file_path_banner_comments_are_flagged_and_sentences_are_allowed(self):
        self.assertEqual(
            rules_of(CORE_FILE, "// crates/wolf-core/src/compat.rs\n//! Module.\n"),
            [lb.RULE_FILE_PATH_BANNER],
        )
        self.assertEqual(
            [v.rule for v in lb.check_python("tools/plug.py", "#!/usr/bin/env python3\n# tools/plug.py\n")],
            [lb.RULE_FILE_PATH_BANNER],
        )
        self.assertEqual(
            rules_of(CORE_FILE, "// crates/wolf-core/src/compat.rs keeps all version gates.\n"),
            [],
        )


class WorkspaceTest(unittest.TestCase):
    def test_the_workspace_is_clean(self):
        violations = lb.lint([p for p in (lb.CRATES, lb.FUZZ, lb.TOOLS, lb.JUSTFILE) if p.exists()])
        self.assertEqual([str(v) for v in violations], [])

    def test_the_command_line_exit_codes(self):
        self.assertEqual(lb.main(["--list"]), 0)
        self.assertEqual(lb.main([str(lb.ROOT / "no" / "such" / "path")]), 2)
        self.assertEqual(lb.main([str(lb.CRATES / "wolf-parsers" / "src" / "map_tree.rs")]), 0)


if __name__ == "__main__":
    unittest.main()
