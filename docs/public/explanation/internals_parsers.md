# wolf-parsers: Binary Formats & Parsers

Technical breakdown of the `wolf-parsers` crate, Kaitai Struct integration, `binrw` binary deserializers, and memory-safe streaming readers.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#crate-responsibilities">Crate Responsibilities</a></li>
    <li><a href="#in-memory-package-reading">In-Memory Package Reading</a></li>
    <li><a href="#declarative-derives--hand-crafted-parsers">Declarative Derives & Hand-Crafted Parsers</a></li>
    <li><a href="#zero-copy--bytesource-streaming">Zero-Copy & ByteSource Streaming</a></li>
    <li><a href="#database--save-containers">Database & Save Containers</a></li>
    <li><a href="#safety--interoperability-invariants">Safety & Interoperability Invariants</a></li>
  </ul>
</details>

---

## Crate Responsibilities

`wolf-parsers` is responsible for decoding raw binary streams into strongly-typed Rust data structures:
- `Game.dat`: Window title, font settings, resolution width/height, frame rate, tile size, and runtime configuration (`WolfGameDat`).
- `CommonEvent.dat`: Common event definitions, parameters, and bytecode command streams (`WolfCommonEventData`).
- `DataBase.dat` / `CDataBase.dat` / `SysDataBase.dat`: Multi-dimensional database matrices with field schemas.
- `MapTree.dat`: Hierarchical map navigation tree.
- `TileSetData.dat`: Autotile mappings and tile collision/passability flags.
- `Map*.mps`: Tile arrays, event pages, and event bytecode.
- `Save*.sav`: Multi-era save state containers.
- Game packages: Reads games packaged by the editor in memory (`ContainerProvider` / `WolfArchive`).

---

## In-Memory Package Reading

EasyWolf reads standard game packages bundled by the editor strictly in memory while the game runs, mirroring `Game.exe`:
- No decoded package data is ever written to disk, browser storage, or caches.
- No extraction, listing-and-dumping API, or command-line dumper exists.
- Games or `.wolfx` files using WOLF RPG Editor Pro protection are recognized and refused.

---

## Declarative Derives & Hand-Crafted Parsers

EasyWolf balances declarative AST decoding with zero-copy stream processing:
- **Declarative `binrw` Derives:** Fixed-layout structures (`DataBase.dat`, `Map*.mps`, `TileSetData.dat`, `CommonEvent.dat`, `MapTree.dat`) enforce little-endianness (`#[br(little)]`), Pascal strings, and dynamic arrays with zero manual byte-offset pointer math.
- **Hand-Crafted Stream Readers:** Package readers, save states (`save_cipher.rs`), and legacy v2.0x `.dat` readers (`legacy_cipher.rs`) bypass derive overhead in favor of bounds-checked slice borrowing and memory-safe streaming.

---

## Zero-Copy & ByteSource Streaming

EasyWolf provides flexible stream reading across desktop, Android, and web targets:

- **In-Memory Reading:** Mounts pre-loaded memory buffers directly, ideal for small games and desktop environments.
- **Random-Access Range Reading:** Uses the `ByteSource` trait to query byte ranges on demand. In web environments, this drives `StreamingVfs`, fetching only requested byte ranges over HTTP without downloading an entire package upfront.

---

## Database & Save Containers

- **Obfuscated v2.0x Databases (`.dat`):** Files with non-zero indicator bytes are decoded via a 3-pass MSVCRT Linear Congruential Generator (LCG) with strides 1, 2, and 5 (`crates/wolf-parsers/src/legacy_cipher.rs`).
- **Native Save States (`.sav`):** Enclosed in 20-byte headers using multi-pass LCG (v2) or 128-byte MT19937 tables with 20-byte block swaps and LZ4 compression (v3).

---

## Safety & Interoperability Invariants

- **Zero `unsafe` Code:** `#![forbid(unsafe_code)]` across the parser crate with strict bounds checking and bounded allocations.
- **Wrapping Arithmetic:** Numeric parsers use explicit wrapping operations (`wrapping_add`, `wrapping_sub`) to match 32-bit x86 behavior safely without overflow panics.
- **Pro Protection Refusal:** Packages protected by **WOLF RPG Editor Pro** are detected and refused with a user-facing message.

---

## Next Steps & Related Documentation

- **Core Simulation:** Read how ASTs are executed in [wolf-core Architecture](internals_core.md).
- **Binary Format References:** Explore [Database Format](../reference/formats_database.md), [Map Format](../reference/formats_maps.md), and [Save State Format](../reference/formats_saves.md).
- **Declarative Schemas:** Inspect the [Kaitai Struct Binary Schemas](../schemas/README.md).
- **Overview:** Return to [Codebase Architecture & Internals](../codebase_internals.md).
