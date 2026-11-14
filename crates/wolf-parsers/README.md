# wolf-parsers

[![Docs](https://img.shields.io/badge/docs-internals--parsers-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_parsers.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_parsers/)
[![Coverage](https://img.shields.io/badge/coverage-95.2%25-brightgreen.svg)](https://mysterken.github.io/EasyWolf/coverage/)

> **Stateless, zero-allocation binary deserializers for WOLF RPG Editor data formats.**

`wolf-parsers` provides pure, memory-safe parsers for all binary assets utilized by the WOLF RPG Editor runtime. It converts raw byte slices into strongly typed Rust data structures (`binrw`). The crate operates strictly on bytes in memory: it performs zero filesystem I/O, makes no system or OS calls, and is 100% compatible with `wasm32-unknown-unknown`.

---

## Supported Formats & Architecture

| Module | Target Format | Key Types / Entry Points | Kaitai Schema |
| :--- | :--- | :--- | :--- |
| [`map`](src/map.rs) | `.mps` map layouts & events | `WolfMap`, `MapEvent`, `EventPage` | [`wolf_map.ksy`](../../docs/public/schemas/wolf_map.ksy) |
| [`map_tree`](src/map_tree.rs) | Map directory hierarchy | `MapTree`, `MapTreeNode` | [`wolf_map_tree.ksy`](../../docs/public/schemas/wolf_map_tree.ksy) |
| [`database`](src/database.rs) | `*.project` & `*.dat` databases | `WolfDatabase`, `WolfDatabaseProject`, `DbDataEntry` | [`wolf_database.ksy`](../../docs/public/schemas/wolf_database.ksy) |
| [`game_dat`](src/game_dat.rs) | Game title & runtime config | `WolfGameDat` | [`wolf_game_dat.ksy`](../../docs/public/schemas/wolf_game_dat.ksy) |
| [`tileset`](src/tileset.rs) | `TileSet.dat` terrain flags | `WolfTileSet`, `WolfTileSetData` | [`wolf_tileset.ksy`](../../docs/public/schemas/wolf_tileset.ksy) |
| [`common_event`](src/common_event.rs) | `CommonEvent.dat` scripts | `WolfCommonEventData`, `CommonEvent` | [`wolf_common_event.ksy`](../../docs/public/schemas/wolf_common_event.ksy) |
| [`command`](src/command.rs) | Opcode byte stream & routes | `EventCommand`, `MovementRoute` | [`wolf_event_command.ksy`](../../docs/public/schemas/wolf_event_command.ksy) |
| [`save_cipher`](src/save_cipher.rs) | `Save*.sav` save states | `NativeSaveCipher`, `SaveHeaderRecord` | [`wolf_save.ksy`](../../docs/public/schemas/wolf_save.ksy) |
| [`wolf_archive`](src/wolf_archive.rs) | `.wolf` package archives | `WolfArchive`, `WolfArchiveError` | [`wolf_archive.ksy`](../../docs/public/schemas/wolf_archive.ksy) |
| [`pe_icon`](src/pe_icon.rs) | Windows `Game.exe` PE icon | `extract_pe_icon` | — |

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
