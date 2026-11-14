# Database Format (DataBase.dat)

Field-level specification for WOLF RPG Editor database files (`DataBase.dat`, `CDataBase.dat`, `SysDatabase.dat`) and companion schemas (`.project`).

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#database-types-and-hierarchy">Database Types and Hierarchy</a></li>
    <li><a href="#binary-header--version-sentinels">Binary Header & Version Sentinels</a></li>
    <li><a href="#project-schema-file-structure">.project Schema File Structure</a></li>
    <li><a href="#dat-instance-data-structure">.dat Instance Data Structure</a></li>
    <li><a href="#field-indexing--row-value-storage">Field Indexing & Row Value Storage</a></li>
    <li><a href="#interactive-schema-viewer">Interactive Schema Viewer</a></li>
  </ul>
</details>

## Database Types and Hierarchy

WOLF RPG Editor maintains three database classes located in `Data/BasicData/`:
1. **User Database (`DataBase.dat` / `DataBase.project`):** Items, weapons, skills, enemies, and game-specific data types (command code 2).
2. **Changeable Database (`CDataBase.dat` / `CDataBase.project`):** Dynamic runtime state modified by player actions during gameplay (command code 0 or 3). Stored in save files using the exact same `DbTypeDat` record format.
3. **System Database (`SysDatabase.dat` / `SysDatabase.project`):** Engine configurations, screen resolutions, font bindings, system sounds, and variable bank capacities (command code 1). Note the lowercase `b` in `SysDatabase`.

## Binary Header & Version Sentinels

A database is distributed as a `.project` (schema/field metadata) and `.dat` (row data) pair. The `.dat` binary header layout is:

- **Indicator Byte (`u8`):** 
  - `0x00`: Unencrypted plain data.
  - Non-zero byte in v2.0x files: Obfuscated with a **3-pass MSVCRT LCG stream cipher** with key seed offsets `[0, 3, 9]` and strides 1, 2, and 5 (`crates/wolf-parsers/src/legacy_cipher.rs`).
- **Magic Signature (9 bytes):** `b"W\0\0OL\0FM\0"`. Byte 5 (`DAT_MAGIC_MODE_INDEX`) is the encoding indicator: `0x55` (`'U'`) for UTF-8 files and `0x00` for Shift-JIS.
- **Version Byte (`u8`):**
  - `0xC3`: Uncompressed payload.
  - `0xC4` (`DATABASE_COMPRESSED_MARKER`): LZ4 compression envelope.
- **Payload Stream:**
  - `type_count: u32`: 32-bit little-endian integer opening the payload (bounded at 1024).
  - Array of `type_count` type records.
  - `footer: u8`: Closes the payload stream and **must equal the file's `version` byte** (`0xC3` or `0xC4`).

## .project Schema File Structure

The `.project` file has no magic signature or indicator byte. It begins immediately with:
1. `type_count: u32`: Total types defined in the schema (bounded at 1024).
2. For each type:
   - `name`: Length-prefixed string (`[len: u32][bytes: len]`).
   - `field_count: u32` followed by `field_count` field name strings.
   - `data_count: u32` followed by `data_count` row name strings.
   - `description`: Length-prefixed string.
   - `type_list_size: u32` followed by `type_list_size` bytes (`u8` per field type).
   - `unknown1_count: u32` followed by `unknown1_count` strings.
   - `string_args_count: u32`, then for each: `arg_count: u32` + `arg_count` strings.
   - `int_args_count: u32`, then for each: `arg_count: u32` + `arg_count` `u32` integers.
   - `default_count: u32` followed by `default_count` `u32` default values.

*Note: In WOLF RPG length-prefixed strings (`WolfString`), `len` includes a single trailing null byte (`0x00`), which is stripped upon decoding.*

## .dat Instance Data Structure

Each type record in `.dat` contains:
1. **Type Separator:** `DATABASE_TYPE_SEPARATOR = [0xFE, 0xFF, 0xFF, 0xFF]` (`-2` as signed 32-bit LE).
2. **Name source (`u32`, `name_source`):** Preserved as-is. It chooses where a row's name comes from (see [Row Names](#row-names)).
3. **Fields Size (`u32`):** Total count of field index info entries (`index_infos`, bounded at 4096).
4. **Conditional String Sentinel:** If the name source is `DATABASE_STRING_INDICATOR` (`0x0001_D4C0`), an extra `WolfString` immediately follows `fields_size`.
5. **Index Infos (`[u32; fields_size]`):** Slot routing indicators per field.
6. **Data Count (`u32`):** Total rows defined for this type (bounded at 65536).
7. **Rows (`[DbRawDataRow; data_count]`):** Row data entries.

## Row Names

A row's name is not always the name stored in the `.project`. The type's name source decides, and it is read each time the name is needed (command 250's `-3` read, a data given by name, the `\udb[` / `\cdb[` / `\sdb[` text codes):

| Name source | Name of row `r` |
| :--- | :--- |
| `0` | The stored name. |
| `1` | The row's first string value, as it is now (a game can keep list titles there and change them while it runs). A row with no string value has no name; the stored name is ignored. |
| `2` | The name of row `r` of the nearest type above whose name source is not `2`. |
| `10000 + t`, `20000 + t`, `30000 + t` | The name of row `r` of type `t` of the system, user, or changeable database. |
| anything else | No name. |

A missing type or row has no name. A borrow from a type with the same name source, or a chain of ten borrows, ends with no name.

## Field Indexing & Row Value Storage

### Slot Routing (`index_infos`)
- `< 1000`: `DbValueIndex::Unassigned` (no storage slot in `.dat`).
- `1000 + n` (`FIELD_INT_BASE`): Maps to row integer slot $n$.
- `2000 + n` (`FIELD_STRING_BASE`): Maps to row string slot $n$.

### Row Value Counts
The values in each row are split into integers then strings:
- `int_count`: Number of `index_infos` entries strictly below `FIELD_STRING_BASE` (`2000`).
- `string_count`: Remaining entries (`fields_size - int_count`).

Each row sequentially reads:
1. `int_values: [i32; int_count]`
2. `string_values: [WolfString; string_count]`

## Interactive Schema Viewer

Explore the real tables, field descriptors, and byte layouts for WOLF's three databases (`System`, `User`, and `Changeable`). Toggle between actual game data types, `.project` schema layouts, `.dat` binary rows, and the slot routing table (`1000+n` / `2000+n`). Use the live slot decoder to test field index mapping:

<div class="wolf-widget" id="schema-viewer">
  <div class="tab-buttons" role="tablist">
    <button class="tab-btn active" data-db="system" role="tab">System Database</button>
    <button class="tab-btn" data-db="user" role="tab">User Database</button>
    <button class="tab-btn" data-db="changeable" role="tab">Changeable Database</button>
  </div>

  <div class="widget-submodes">
    <button class="widget-submode-btn active" data-submode="types">Real Database Types & Fields</button>
    <button class="widget-submode-btn" data-submode="project">.project Schema Layout</button>
    <button class="widget-submode-btn" data-submode="dat">.dat Row Data Layout</button>
    <button class="widget-submode-btn" data-submode="slots">Slot Routing Rules</button>
  </div>

  <div style="background: rgba(0, 0, 0, 0.2); border: 1px solid var(--theme-popup-border, rgba(128, 128, 128, 0.25)); border-radius: 6px; padding: 10px 14px; margin: 10px 0; display: flex; flex-wrap: wrap; align-items: center; gap: 12px; font-size: 12.5px;">
    <span style="font-weight: 600;">🔢 Live Slot Decoder:</span>
    <input type="number" data-role="slot-input" placeholder="Enter index (e.g. 1004, 2002)" style="background: var(--bg); color: var(--fg); border: 1px solid var(--theme-popup-border, rgba(128, 128, 128, 0.35)); border-radius: 4px; padding: 4px 8px; font-size: 12.5px; width: 170px;" />
    <span data-role="slot-result" class="hud-val-info">Type an index info to test routing</span>
  </div>

  <p class="wolf-widget-note" data-role="summary"></p>
  <div class="wolf-widget-scroll">
    <table class="wolf-widget-results">
      <thead><tr><th>Field / Offset</th><th>Name / Descriptor</th><th>Type</th><th>Description / Parsing Invariant</th></tr></thead>
      <tbody data-role="rows"></tbody>
    </table>
  </div>
</div>

Type indices are defined by each game's data, not by the format: the file only stores `type_count`, and a game can add, remove or reorder types. Always look types up by name from the `.project` file.
