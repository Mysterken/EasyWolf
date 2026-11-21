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
- Games using WOLF RPG Editor Pro protection are recognized and refused: a protected header or any `.wolfx` file other than a wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) stops playback immediately. Keyless wrapped fonts are decoded strictly in volatile RAM (`wolfx::unwrap_wolfx_font`, gated by `default-framing` and SFNT/TTC header validation) so authorial typography renders in game without ever writing to disk; keyed or non-font payloads are rejected.

---

## Archive Framing Candidates (`ArchiveKeyConfig`)

`WolfArchive` reads an archive with the framing parameters (passwords, seeds, salts, blocks) held by an `ArchiveKeyConfig`:

- **Built-in defaults:** The editor's standard runtime parameters are compiled in with the `default-framing` Cargo feature, which is on by default. `ArchiveKeyConfig::platform_default()` starts from them; `ArchiveKeyConfig::empty()` holds nothing. `cargo build -p wolf-parsers --no-default-features` ships empty defaults, so the reader opens only archives whose framing a user adds.
- **Additive merge:** `ArchiveKeyConfig::merge()` adds a user's own candidates to the defaults and never takes one away. The host registry exposes this as `merge_archive_keys()`.
- **Optional `keys.toml`:** `ArchiveKeyConfig::from_str` parses a small TOML subset (see [Package Passphrases & Protected Games](../guides/packaging_assets.md#2-optional-local-keystoml-additive-extension)). A parse error names the line and the field and never repeats the bytes written there. The file is optional; EasyWolf ships none.
- **Wrapped-font helper:** `is_wolfx_font_name` tells a wrapped font name (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`, in any letter case) from any other `.wolfx` name.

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
- **Thread-Safe Sources:** `ByteSource` is `Send + Sync` and is read through `&self`, so several threads can read entries of one archive at the same time. A source with a single read position serializes its own reads; a positional file reader needs no lock.

---

## Database & Save Containers

- **Obfuscated v2.0x Databases (`.dat`):** Files with non-zero indicator bytes are decoded via a 3-pass MSVCRT Linear Congruential Generator (LCG) with strides 1, 2, and 5 (`crates/wolf-parsers/src/legacy_cipher.rs`).
- **Native Save States (`.sav`):** Enclosed in 20-byte headers using multi-pass LCG (v2) or 128-byte MT19937 tables with 20-byte block swaps and LZ4 compression (v3).

---

## Safety & Interoperability Invariants

- **Zero `unsafe` Code:** `#![forbid(unsafe_code)]` across the parser crate with strict bounds checking and bounded allocations.
- **Wrapping Arithmetic:** Numeric parsers use explicit wrapping operations (`wrapping_add`, `wrapping_sub`) to match 32-bit x86 behavior safely without overflow panics.
- **Pro Protection Refusal:** Packages protected by **WOLF RPG Editor Pro** are detected and refused with a user-facing message (`WolfArchiveError::Protected` in the parser crate, `Refusal::Protected` in the host). The only `.wolfx` exception is a keyless wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`), which is decoded strictly in RAM for typography rendering (with fallback if `default-framing` is off or invalid). The crate contains no Pro archive or general `.wolfx` decryption logic.

---

## Next Steps & Related Documentation

- **Core Simulation:** Read how ASTs are executed in [wolf-core Architecture](internals_core.md).
- **Binary Format References:** Explore [Database Format](../reference/formats_database.md), [Map Format](../reference/formats_maps.md), and [Save State Format](../reference/formats_saves.md).
- **Declarative Schemas:** Inspect the [Kaitai Struct Binary Schemas](../schemas/README.md).
- **Overview:** Return to [Codebase Architecture & Internals](../codebase_internals.md).
