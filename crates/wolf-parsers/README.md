# wolf-parsers

Stateless readers for the WOLF RPG binary formats. Each reads bytes and returns a typed Rust
structure; nothing here touches the file system, the clock or the platform, so the crate builds
for every target, `wasm32-unknown-unknown` included.

## What it reads

| Module | Format |
| --- | --- |
| `map`, `map_tree` | `.mps` maps and the map tree |
| `database`, `game_dat`, `tileset` | `.project` / `.dat` databases, `Game.dat`, tile sets |
| `common_event`, `command` | common events and the event command stream |
| `text` | Shift-JIS (`CP932`) strings with their length prefixes |
| `save_cipher`, `legacy_cipher` | the save-file and legacy lightweight ciphers |
| `wolf_archive` | standard `.wolf` archives, decoded in memory only |
| `pe_icon` | the icon resource of a game's `Game.exe` |

## Conventions

- Structures are declared with `binrw`; reads go through `ByteSource` and the `bounded` helpers,
  which reject any length that runs past the input.
- Errors are values (`error`), never panics: a damaged file is reported, not trusted.
- Archive handling follows the repository's archive policy: nothing is extracted to disk.

## Tests

`cargo test -p wolf-parsers`. Fixture-backed tests skip themselves when the local game fixtures
are absent.
