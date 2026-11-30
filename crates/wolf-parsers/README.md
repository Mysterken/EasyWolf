# wolf-parsers

[![Docs](https://img.shields.io/badge/docs-internals--parsers-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_parsers.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_parsers/)
[![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fmysterken.github.io%2FEasyWolf%2Fcoverage%2Fbadge-wolf-parsers.json)](https://mysterken.github.io/EasyWolf/coverage/)

> **Stateless, bounds-checked binary deserializers for WOLF RPG Editor data formats.**

`wolf-parsers` provides pure, memory-safe parsers for the binary assets read by the WOLF RPG Editor runtime (`#![forbid(unsafe_code)]`). It converts raw byte slices into strongly typed Rust data structures via `binrw`. The crate operates strictly on bytes in memory: it performs zero filesystem I/O, makes no system or OS calls, and compiles cleanly to `wasm32-unknown-unknown`.

---

## Supported Formats & Architecture

| Module | Target Format | Key Types / Entry Points | Kaitai Schema |
| :--- | :--- | :--- | :--- |
| [`map`](src/map.rs) | `.mps` map layouts & events | `WolfMap`, `WolfMapEvent`, `EventPage` | [`wolf_map.ksy`](../../docs/public/schemas/wolf_map.ksy) |
| [`map_tree`](src/map_tree.rs) | `MapTree.dat` directory hierarchy | `MapTree`, `MapTreeNode` | [`map_tree.ksy`](../../docs/public/schemas/map_tree.ksy) |
| [`database`](src/database.rs) | `*.project` & `*.dat` databases | `WolfDatabase`, `WolfDatabaseDat`, `WolfDatabaseProject` | [`database.ksy`](../../docs/public/schemas/database.ksy), [`database_project.ksy`](../../docs/public/schemas/database_project.ksy) |
| [`game_dat`](src/game_dat.rs) | `Game.dat` title & runtime config | `WolfGameDat` | [`basic_data.ksy`](../../docs/public/schemas/basic_data.ksy) |
| [`tileset`](src/tileset.rs) | `TileSetData.dat` terrain flags | `WolfTileSet`, `WolfTileSetData` | [`tileset_data.ksy`](../../docs/public/schemas/tileset_data.ksy) |
| [`common_event`](src/common_event.rs) | `CommonEvent.dat` scripts | `WolfCommonEventData`, `CommonEvent` | — |
| [`command`](src/command.rs) | Event opcode byte stream & routes | `EventCommand`, `MovementRoute`, `RouteCommand` | [`wolf_command.ksy`](../../docs/public/schemas/wolf_command.ksy) |
| [`text`](src/text.rs) | Shift-JIS / UTF-8 encoded strings | `WolfString`, `WolfEncoding` | [`wolf_string.ksy`](../../docs/public/schemas/wolf_string.ksy) |
| [`save_cipher`](src/save_cipher.rs) | `Save*.sav` save headers & framing | `NativeSaveCipher`, `SaveHeaderRecord` | [`wolf_save.ksy`](../../docs/public/schemas/wolf_save.ksy) |
| [`wolf_archive`](src/wolf_archive/) | `.wolf` package archives | `WolfArchive`, `ArchiveKeyConfig`, `WolfArchiveError` | — |
| [`pe_icon`](src/pe_icon.rs) | Windows `Game.exe` PE icon | `extract_pe_icon` | — |
| [`pe_version`](src/pe_version.rs) | `Game.exe` file version, and the engine's record of it | `read_exe_version`, `ExeVersion` | — |

---

## Feature Flags

| Feature | Default | Description |
| :--- | :--- | :--- |
| `default-framing` | **Yes** | Compiles in the editor's standard runtime archive framing parameters. `cargo build -p wolf-parsers --no-default-features` ships empty defaults; archives then open only with candidates added through an optional, additive `ArchiveKeyConfig` (`keys.toml`). |

---

## Core Design Invariants

1. **Zero-Allocation Steady-State:** Deserialization parses byte slices through [`ByteSource`](src/byte_source.rs) and slices memory directly without unneeded heap reallocations.
2. **Defensive Bounds Verification:** Corrupted or adversarial length prefixes are strictly validated against buffer boundaries using `bounded::read_bounded_vec` to prevent Out-Of-Memory (OOM) attack vectors.
3. **Structured Error Propagation:** Parsers return `Result<T, ParserError>` values and never panic. Malformed streams, truncated records, or invalid crypt-magic headers are caught and cleanly reported.
4. **Declarative Kaitai Backing:** Binary layouts mirror declarative Kaitai Struct schemas in `docs/public/schemas/`, ensuring clean-room behavioral specification and verifiable reversibility.

---

## Usage Example

```rust
use wolf_parsers::{WolfMap, ParserResult};

fn load_map(bytes: &[u8]) -> ParserResult<()> {
    // Deserialize binary .mps map data directly from bytes in memory
    let map = WolfMap::from_bytes(bytes)?;
    println!("Map dimensions: {}x{}", map.width, map.height);
    println!("Event count: {}", map.events.len());
    Ok(())
}
```

---

## In-Depth Documentation

* 📖 [**Binary Format Parsers & Kaitai Schemas**](https://mysterken.github.io/EasyWolf/explanation/internals_parsers.html) — Comprehensive breakdown of headers, variable-length field encodings, and legacy XOR ciphers.
* 🦀 [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_parsers/) — Complete type, trait, and struct reference.

---

## Testing & Quality Gates

```bash
# Run unit and regression tests
cargo test -p wolf-parsers

# Run standalone archive and parser fuzzers
just fuzz-smoke
```
