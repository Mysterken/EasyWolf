# Technical Reference

WOLF RPG Editor stores project metadata, database records, tile properties, and maps in proprietary binary formats. EasyWolf parses these files with strict backward compatibility across editor versions v2.00 through v3.73+.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#file-format-summary">File Format Summary</a></li>
    <li><a href="#common-data-structures">Common Data Structures</a></li>
    <li><a href="#database-format-databasedat">Database Format (DataBase.dat)</a></li>
    <li><a href="#map-format-mapmps">Map Format (Map*.mps)</a></li>
    <li><a href="#save-file-format-savesav">Save File Format (Save*.sav)</a></li>
    <li><a href="#engine-savestate-format-ewstate">Engine Savestate Format (.ewstate)</a></li>
    <li><a href="#declarative-schemas">Declarative Schemas</a></li>
  </ul>
</details>

## File Format Summary

<div class="widget-submodes" id="format-filter-bar">
  <button class="widget-submode-btn active" data-filter="all">All Formats</button>
  <button class="widget-submode-btn" data-filter="dat">Databases & Config (.dat)</button>
  <button class="widget-submode-btn" data-filter="mps">Maps & Events (.mps)</button>
  <button class="widget-submode-btn" data-filter="sav">Save States (.sav)</button>
  <button class="widget-submode-btn" data-filter="wolf">Archives (.wolf)</button>
</div>

<div class="format-summary-table">

| File | Purpose | Header / Magic |
| :--- | :--- | :--- |
| `Game.dat` | Project configuration, font parameters, start map | Indicator `0x00` + `b"W\0\0OL\0FM"` + mode `u8` |
| `DataBase.dat` | User, Changeable, and System Database tables | Indicator `0x00` + `b"W\0\0OL\0FM\0"` + version |
| `TileSetData.dat` | Autotile mapping, passability tags, layer tags | Indicator `0x00` + `b"W\0\0OL\0FM\0"` + version |
| `MapTree.dat` | Map folder hierarchy and display names | Tree node records (no magic header) |
| `Map*.mps` | Individual map tile layers, event commands, routes | `[0; 10]` + `b"WOLFM\0"` + mode `u32` + ver `u32` |
| `Save*.sav` | Saved game states (encrypted variable store & state) | 20-byte native cipher header |
| `.wolf` | Package container (`DXArchive` v3, v6 or v8) | `b"DX\x03\x00"`, `b"DX\x06\x00"`, or `b"DX\x08\x00"` |
| `.ewstate` | EasyWolf's own savestate: the whole running engine, mid-tick | `b"EWSTZ\0\x01\0"` (deflated) or `b"EWSTATE\0"` |
| `.ewbug.zip` | EasyWolf bug bundle: two savestates, the input between them, a screenshot and the report | ZIP (`b"PK\x03\x04"`) |

</div>

## Common Data Structures

### Variable-Length Integers & Strings

- **32-Bit Signed Integers:** Stored in little-endian two's complement format (`i32`).
- **Strings:** Encoded with a 4-byte little-endian byte-length prefix followed by character data. Character data is encoded in Shift-JIS (CP932) on legacy versions, or UTF-8 on modern WOLF v3.00+ UTF-8 editions.
- **Byte Markers:** Sections throughout `DataBase.dat` and `Map*.mps` are delimited by specific terminator bytes (`0x99`, `0x9A`, `0x8F`) to verify parser framing.

## Database Format (`DataBase.dat`)

WOLF RPG Editor maintains three databases located in `Data/BasicData/`:
1. **User Database (`DataBase.dat` / `DataBase.project`):** Static game data configured by the creator (actors, items, skills, enemies).
2. **Changeable Database (`CDataBase.dat` / `CDataBase.project`):** Dynamic runtime state modified by player actions during gameplay.
3. **System Database (`SysDatabase.dat` / `SysDatabase.project`):** Engine configurations, screen modes, and system font bindings.

### Database Header Layout

Each `.dat` file opens with an indicator byte, magic signature, and version marker:

| Offset | Type | Field Name | Description |
| :--- | :--- | :--- | :--- |
| `0x00` | `u8` | Indicator Byte | `0x00` = unencrypted, non-zero = obfuscated (v2.0x) |
| `0x01` | `[u8; 9]` | Header Magic | `b"W\0\0OL\0FM\0"` (byte 5 is `0x55` for UTF-8) |
| `0x0A` | `u8` | Version Byte | `0xC3` = uncompressed, `0xC4` = LZ4 compressed |
| Payload | `u32` | Type Count | Number of database types in file |

## Map Format (`Map*.mps`)

Map files encode visual tile layers, collision attributes, and event scripts:

### Tile Layers

Maps define tile layers (3 layers in versions `< 0x67`, dynamic layer counts in versions `>= 0x67`):
- **Base Layers:** Ground, paths, and solid wall/object tiles.
- **Overhead Layers:** Treetops, roofs, and star-passability tiles rendered above character sprites.

Tile IDs are packed as 32-bit integers indexing into the map's active tileset texture atlas, stored column by column.

## Save File Format (`Save*.sav`)

Save files preserve mutable game state across play sessions:
- **Native Container Header:** 20-byte obfuscated header (3-pass LCG in v2.x, MT19937 + LZ4 block in v3.x).
- **Header Record (`0x19`):** Title length, title string (Shift-JIS or UTF-8), and version magic (`0x7B` through `0xA0`).
- **State Stream Records:** Sequential records containing Map Record, System Block (play time, window settings, BGM), Variable Block (normal variable banks, map event selves, common event selves), Hero & Party records, and Picture state.
- **Changeable Database:** Full database types (`CdbType`) serialized after tail marker `0x6F`.

## Engine Savestate Format (`.ewstate`)

A savestate is EasyWolf's own format, not a game save: it holds everything the next tick reads, so a
restored game goes on bit for bit as it would have. That covers the interpreters mid-command (call
stack, open loops, a half-typed message, an open choice, waits), every character mid-step and
mid-route, pictures mid-move and mid-effect, the random generator's state, the databases as the
commands left them, the key state, the music, and the host's clocks, camera and map tiles. Hosts
write it with `EngineHost::capture_state_bytes` and read it with `EngineHost::restore_state_bytes`.
A state taken in another game (the titles differ) is refused unless it is restored with
`restore_state_bytes_unchecked`.

- **Outer wrapper:** `b"EWSTZ\0\x01\0"`, the inflated length (`u64` LE), then a zlib stream. A raw
  `EWSTATE` state is accepted too.
- **Header:** `b"EWSTATE\0"`, format version `u16` (1), flags `u16`, then the length-prefixed meta
  (game title, `Game.dat` version and footer byte, tick count, play time, map ID, hero tile). The
  meta can be read without decoding the rest (`EngineHost::peek_state_meta`).
- **Sections:** `tag: u16`, `len: u32`, body. The core's tags are 1 to 6 (variables and RNG,
  databases, characters, interpreters, visuals, audio and input); host tags start at `0x100`. A
  reader skips tags it does not know.
- **Interpreter frames** are stored as their source (a common event ID, or a map, event and page)
  and their place in it, not as commands: a restore binds them to the game's data again.

### Bug bundles (`.ewbug.zip`)

A bug bundle (`EngineHost::build_bug_bundle`; <kbd>F10</kbd> on desktop with Developer Mode on) is
a plain ZIP archive: `manifest.json` (schema version 1: game, `Game.dat` version, ticks, map, hero
tile, replay base), `state.ewstate` (the moment it was taken), `pre_state.ewstate` (a rolling state
3 to 6 seconds earlier), `screenshot.png`, `report.txt`, and `recent_input.jsonl` /
`recent_mouse.jsonl` (the input from the pre-state's tick on, in the headless tools' script
format, tick 0 being the pre-state's). `wolf_host::extract_state_from_bundle` opens either a bundle
or a `.ewstate` file; `wolf-desktop --load-state` and the `replay_state` example take both. See
[Diagnostics HUD & Telemetry](reference/diagnostics_hud.md#savestates-the-time-machine-and-bug-bundles-desktop).

Detailed field-level specifications are available in the subsections:
- [Format Overview & Container Architecture](reference/formats_overview.md)
- [Database Format (DataBase.dat)](reference/formats_database.md)
- [Map Format (Map*.mps)](reference/formats_maps.md)
- [Save State Format (Save*.sav)](reference/formats_saves.md)
- [Kaitai Struct Binary Schemas](schemas/README.md)
- [CLI Packaging & Runtime Reference](reference/cli_tools.md)
- [Diagnostics HUD & Telemetry](reference/diagnostics_hud.md)

## Declarative Schemas

All binary formats are backed by language-agnostic **Kaitai Struct (`.ksy`)** schemas located in `schemas/`. These schemas serve as the single source of truth for binary layouts across the project.
