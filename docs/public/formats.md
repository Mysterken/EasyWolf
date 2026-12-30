# Technical Reference

WOLF RPG Editor stores project metadata, database records, tile properties, and maps in proprietary binary formats. EasyWolf parses these files with strict backward compatibility across editor versions v2.00 through v3.73+.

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
| `MapTree.dat` | Map folder hierarchy (`parent_id`, `map_id` pairs) | `[0; 10]` + `0x90` header, `0xBC` footer |
| `Map*.mps` | Individual map tile layers, event commands, routes | `[0; 10]` + `b"WOLFM\0"` + mode `u32` + ver `u32` |
| `Save*.sav` | Saved game states (variable store & state) | Obfuscated, versioned container |
| `.wolf` | Package container (`DXArchive` v3, v6, or v8) | `b"DX\x08\x00"` (v8 plaintext); XOR-masked `DX\x03\x00` / `DX\x06\x00` on disk (v3/v6) |
| `.ewstate` | EasyWolf's own savestate: the whole running engine, mid-tick | `b"EWSTZ\0\x01\0"` (deflated) or `b"EWSTATE\0"` |
| `.ewmoment` | A moment of "Save anywhere": a savestate with a small picture, when it was made and what it was made from | `b"EWMOMENT"` |
| `.ewbug.zip` | EasyWolf bug bundle: savestates, the input between them, a screenshot, the report and a copy of the save the game was loaded from | ZIP (`b"PK\x03\x04"`) |

</div>

## Common Data Structures

### Variable-Length Integers & Strings

- **32-Bit Signed Integers:** Stored in little-endian two's complement format (`i32`).
- **Strings:** Encoded with a 4-byte little-endian byte-length prefix followed by character data. Character data is encoded in Shift-JIS (CP932) on legacy versions, or UTF-8 on modern WOLF v3.00+ UTF-8 editions.
- **Byte Markers:** Sections throughout binary files are delimited by format-specific framing bytes (`[0xFE, 0xFF, 0xFF, 0xFF]` type separators and version-matching footers in `DataBase.dat`; `0x6F`, `0x70`, `0x79`, `0x7A`, and `0x66` in `Map*.mps`; `0x8F` in `CommonEvent.dat`).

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
| `0x0A` | `u8` | Version Byte | `0xC4` = LZ4 compressed (`[dec_size: u32][enc_size: u32][lz4_block]` at `0x0B`); any other byte (e.g. `0xC3`) = uncompressed |
| Payload | `u32` | Type Count | Number of database types opening the (decompressed) payload |

## Map Format (`Map*.mps`)

Map files encode visual tile layers, collision attributes, and event scripts:

### Tile Layers

Maps define tile layers (3 layers in versions `< 0x67`, dynamic layer counts in versions `>= 0x67`):
- **Base Layers:** Ground, paths, and solid wall/object tiles.
- **Overhead Layers:** Treetops, roofs, and star-passability tiles rendered above character sprites.

Tile IDs are packed as 32-bit integers indexing into the map's active tileset texture atlas, stored column by column.

## Save File Format (`Save*.sav`)

Save files preserve mutable game state across play sessions:
- **Container:** Saves are stored in an obfuscated, versioned container that EasyWolf reads and writes, so they work in both programs (`crates/wolf-parsers/src/save_cipher.rs`).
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
- **Header:** `b"EWSTATE\0"`, format version `u16` (2; version 1 states still load), flags `u16`, then the length-prefixed meta
  (game title, `Game.dat` version and footer byte, tick count, play time, map ID, hero tile). The
  meta can be read without decoding the rest (`EngineHost::peek_state_meta`).
- **Sections:** `tag: u16`, `len: u32`, body. The core's tags are 1 to 10 (variables and RNG,
  databases, characters, interpreters, visuals, audio and input, screen masks, shadows, picture
  filters, and motion history); host tags start at `0x100`. A reader skips tags it does not know.
- **Interpreter frames** are stored as their source (a common event ID, or a map, event and page)
  and their place in it, not as commands: a restore binds them to the game's data again.

### Bug bundles (`.ewbug.zip`)

A bug bundle (`EngineHost::build_bug_bundle`; <kbd>F10</kbd> on desktop with Developer Mode on) is
a plain ZIP archive: `manifest.json` (schema version 1: game, `Game.dat` version, ticks, map, hero
tile, replay base), `state.ewstate` (the moment it was taken), `pre_state.ewstate` (a rolling state
3 to 6 seconds earlier), `screenshot.png`, `report.txt`, and `recent_input.jsonl` /
`recent_mouse.jsonl` (the input from the pre-state's tick on, in the headless tools' script
format, tick 0 being the pre-state's).

Since 0.1.1 it also holds a long recording, so that a bug can be replayed from a save:

- `start/`: the save files the game was loaded from, as they were read (the slot, the file the
  engine keeps its pictures in, and `Save/System.sav`), under their own paths. There is none for a
  new game. **This is a copy of the player's save.**
- `start_state.ewstate`: a savestate of the first tick after the load or the new game.
- `start_input.jsonl` and `start_mouse.jsonl`: every key and pointer change since, in the format of
  `recent_*.jsonl`, tick 0 being the start state's. A line with an `action` field is something done
  outside the game's keys (`f12`, `title`, `restart`, `choice`, `text`).
- `previous_start/`: the same for the start before (save files, state and input up to the latest
  start), while the two together are inside the limit.

A recording is kept for at most 36 000 ticks (10 minutes at 60 a second) or 8 MiB of input per
start. Past the limit the save and the first state stay and the input is left out. In
`manifest.json`, `start` says `kind` (`save`, `new_game`, `test_start` or `unknown`), `save` (the file name),
`tick`, `ticks` and `complete`; `previous_start` has the same fields or is `null`. A start is
`unknown` when Developer Mode was turned on after it, or a savestate was restored since; no
`start*` entry is written then. The `schema_version` stays 1: the entries are additions, and a
bundle without them opens as before.

A `test_start` was made by the developer key <kbd>Shift</kbd>+<kbd>F9</kbd>: a save of the game,
written in memory only and loaded at once. Its `save` is the slot to use when the file is put
beside the game (`SaveData01.sav`), and `system` names the `System.sav` that goes with it (or is
`null`). `previous_start` is `null` for it, as no input leads to that save.

`wolf_host::extract_state_from_bundle` opens either a bundle
or a `.ewstate` file; `wolf-desktop --load-state` and the `replay_state` binary (`cargo run -p wolf-tools --bin replay_state`) take both. See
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
