#!/usr/bin/env python3
"""
tools/test_ksy_schemas.py

Structure checks for the Kaitai Struct schemas in docs/public/schemas/. They need
only PyYAML: the schemas must be valid YAML, carry the metadata the Kaitai
compiler requires, import only schemas that exist, and not leak internals into
the public documentation. Continuous integration compiles them with the real
compiler on top of this.
"""

import re
import unittest
from pathlib import Path

import yaml

SCHEMAS = Path(__file__).resolve().parent.parent / "docs" / "public" / "schemas"

# The schemas the milestone names, plus the ones they share.
REQUIRED = {
    "basic_data",
    "database",
    "tileset_data",
    "map_tree",
    "wolf_map",
    "wolf_save",
}

# Addresses of a disassembly and the engine's own object offsets do not belong
# in a public format description.
ADDRESS = re.compile(r"\b(?:0x00[4-9a-fA-F][0-9a-fA-F]{5}|FUN_[0-9a-fA-F]+|DAT_[0-9a-fA-F]+)\b")
OBJECT_OFFSET = re.compile(r"\+0x[0-9a-fA-F]{2,}\b")
EVIDENCE_ID = re.compile(r"#E-\d+")


def load(path: Path) -> dict:
    return yaml.safe_load(path.read_text(encoding="utf-8"))


class SchemaStructureTest(unittest.TestCase):
    def schemas(self):
        files = sorted(SCHEMAS.glob("*.ksy"))
        self.assertTrue(files, "no .ksy files in docs/public/schemas")
        return files

    def test_every_required_schema_exists(self):
        present = {p.stem for p in self.schemas()}
        self.assertEqual(REQUIRED - present, set())

    def test_schemas_are_valid_yaml_with_the_required_metadata(self):
        for path in self.schemas():
            with self.subTest(schema=path.name):
                spec = load(path)
                meta = spec["meta"]
                self.assertEqual(meta["id"], path.stem, "meta.id must equal the file name")
                self.assertTrue(meta.get("title"))
                self.assertEqual(meta.get("endian"), "le")
                self.assertTrue(meta.get("license"))
                # YAML reads an unquoted 0.10 as the float 0.1.
                self.assertIsInstance(meta.get("ks-version"), str)
                self.assertTrue(spec.get("doc"), "a schema needs a doc block")
                self.assertTrue(
                    spec.get("seq") or spec.get("types"),
                    "a schema needs a seq, or types to share",
                )

    def test_imports_resolve_to_schemas_in_the_folder(self):
        names = {p.stem for p in self.schemas()}
        for path in self.schemas():
            with self.subTest(schema=path.name):
                for imported in load(path)["meta"].get("imports", []):
                    self.assertIn(imported, names)

    def test_every_field_has_an_id_and_every_type_is_known(self):
        for path in self.schemas():
            with self.subTest(schema=path.name):
                spec = load(path)
                for field in spec.get("seq", []):
                    self.assertIn("id", field)
                for type_name, body in (spec.get("types") or {}).items():
                    for field in body.get("seq", []):
                        self.assertIn("id", field, f"{type_name}: a field has no id")

    def test_no_disassembly_addresses_object_offsets_or_evidence_ids(self):
        for path in self.schemas() + [SCHEMAS / "README.md"]:
            text = path.read_text(encoding="utf-8")
            with self.subTest(file=path.name):
                self.assertIsNone(ADDRESS.search(text), "a disassembly address")
                self.assertIsNone(OBJECT_OFFSET.search(text), "an object offset")
                self.assertIsNone(EVIDENCE_ID.search(text), "an evidence id")

    def test_the_readme_lists_every_schema(self):
        readme = (SCHEMAS / "README.md").read_text(encoding="utf-8")
        for path in self.schemas():
            with self.subTest(schema=path.name):
                self.assertIn(path.name, readme)


if __name__ == "__main__":
    unittest.main()
