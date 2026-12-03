# WOLF RPG binary format schemas

Vendor-neutral [Kaitai Struct](https://kaitai.io/) descriptions of the binary
files a WOLF RPG game ships and saves. They document the formats for tool
authors, translators and modders. Each schema is checked against real game files
before it lands here, and the EasyWolf parsers in `crates/wolf-parsers` read the
same layouts.

| Schema | File | What it describes |
|--------|------|-------------------|
| [`basic_data.ksy`](basic_data.ksy) | `Data/BasicData/Game.dat` | Window title, fonts, tile size, frame rate and screen resolution. |
| [`database.ksy`](database.ksy) | `DataBase.dat`, `CDataBase.dat`, `SysDatabase.dat` | Database types, rows and values. The system database holds the system variables and engine tables. |
| [`database_project.ksy`](database_project.ksy) | `DataBase.project`, `CDataBase.project`, `SysDatabase.project` | Type, field and row names, and field descriptors. |
| [`tileset_data.ksy`](tileset_data.ksy) | `Data/BasicData/TileSetData.dat` | Tilesets, auto-tile sheets, tag numbers and passability bit masks. |
| [`map_tree.ksy`](map_tree.ksy) | `Data/BasicData/MapTree.dat` | The editor's map hierarchy. |
| [`wolf_map.ksy`](wolf_map.ksy) | `Data/MapData/*.mps` | Tile layers, events, pages, start conditions and movement routes. |
| [`wolf_save.ksy`](wolf_save.ksy) | `Save/*.sav` | The save container, the header record, and the state stream of the layouts `0x7D` (2.x) to `0xA0` (3.x). |

<div class="wolf-widget" id="ksy-workbench">
  <div style="font-weight: 700; font-size: 13.5px; margin-bottom: 8px;">Interactive Kaitai Schema Workbench (Complete Catalog)</div>
  <p style="font-size: 12.5px; color: var(--fg); opacity: 0.85; margin: 0 0 10px 0;">Select any of the 9 formal Kaitai Struct schemas to inspect its target file, parameter contract, and structural role:</p>
  <div class="widget-submodes" style="display: flex; flex-wrap: wrap; gap: 6px;">
    <button class="widget-submode-btn active" data-ksy="map">wolf_map.ksy</button>
    <button class="widget-submode-btn" data-ksy="save">wolf_save.ksy</button>
    <button class="widget-submode-btn" data-ksy="database">database.ksy</button>
    <button class="widget-submode-btn" data-ksy="database_project">database_project.ksy</button>
    <button class="widget-submode-btn" data-ksy="basic_data">basic_data.ksy</button>
    <button class="widget-submode-btn" data-ksy="tileset_data">tileset_data.ksy</button>
    <button class="widget-submode-btn" data-ksy="map_tree">map_tree.ksy</button>
    <button class="widget-submode-btn" data-ksy="wolf_command">wolf_command.ksy</button>
    <button class="widget-submode-btn" data-ksy="wolf_string">wolf_string.ksy</button>
  </div>
  <div class="hud-card" style="margin-top: 10px;">
    <div class="hud-card-title">Schema: <span data-role="ksy-file">wolf_map.ksy</span></div>
    <div class="hud-metric-row"><span>Target Format:</span><span class="hud-val-info" data-role="ksy-target">Data/MapData/Map*.mps</span></div>
    <div class="hud-metric-row"><span>Purpose:</span><span data-role="ksy-purpose">Parses Map*.mps layers, event headers, movement routes, and opcode bytecode.</span></div>
    <div class="hud-metric-row"><span>Parameters:</span><span class="hud-val-info" data-role="ksy-params">endian: le (little-endian throughout)</span></div>
    <div class="hud-metric-row"><span>Validation:</span><span style="font-family: monospace; font-size: 11.5px;" data-role="ksy-cmd">python3 tools/test_ksy_schemas.py</span></div>
  </div>
</div>

Shared by the schemas above:

| Schema | What it describes |
|--------|-------------------|
| [`wolf_string.ksy`](wolf_string.ksy) | The length-prefixed string every file uses. |
| [`wolf_command.ksy`](wolf_command.ksy) | The event command and movement route encoding. |

## Using them

Compile with the [Kaitai Struct compiler](https://kaitai.io/#download), for
example to Python:

```sh
kaitai-struct-compiler -t python --outdir out docs/public/schemas/wolf_map.ksy
```

The compiler follows the `imports` itself, as long as the files stay in one
folder.

Two things differ from a plain parse:

- **Text encoding.** The encoding is not stored with a string. A file that
  carries a mode byte of `0x55` is UTF-8. Every other file is Shift-JIS as
  Windows defines it (CP932). Schemas for files without a mode byte
  (`database_project.ksy` and `wolf_save.ksy`) take an `is_utf8` parameter;
  pass it when you create the parser. The schemas name the encoding `CP932`; if
  your runtime does not know it, use its alias (`Windows-31J` or `MS932`).
- **Processing routines.** Kaitai Struct has no LZ4 and no save cipher, so the
  schemas call routines you supply:

  | Routine | Used by | Does |
  |---------|---------|------|
  | `wolf_lz4(dec_size)` | `wolf_map`, `database`, `wolf_save` | Decompresses a raw LZ4 block (not an LZ4 frame) to `dec_size` bytes. |
  | `wolf_save_v2(key0, key3, key9)` | `wolf_save` | Undoes the 2.x save obfuscation. |
  | `wolf_save_v3(key0, key1, key5, swap_a, swap_b)` | `wolf_save` | Undoes the 3.x save obfuscation. |

  The save routines are small. `crates/wolf-parsers/src/save_cipher.rs` is the
  reference implementation.

## What the schemas do not cover

- **Protected games.** A data file whose first byte is not `0x00`, a
  `.wolfx` file, and a protected archive do not match these schemas, and
  EasyWolf does not read them.
- **2.0x data files.** Games of the 2.0x generation hide the magic of their
  `.dat` files behind a light obfuscation. Undo it first; the plain bytes then
  match.
- **Fields nobody has decoded.** They appear as opaque runs of a known size
  (`run_<n>`, `*_words`, `reserved`), so a reader can still walk the whole file.
- **What an opcode does.** `wolf_command.ksy` describes how a command is
  stored. The behavior of each opcode is documented with the engine.

## Checking a change

`python3 tools/test_ksy_schemas.py` checks the structure of every schema (valid
YAML, quoted `ks-version`, `meta.id` equal to the file name, `imports` that
resolve). Continuous integration runs these checks on every commit via the
Python tool suite (`tools/run_tool_tests.py`).
