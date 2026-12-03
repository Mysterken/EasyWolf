# Save State Pipeline

How EasyWolf decodes native WOLF RPG `.sav` files in a single linear pass and writes save data atomically without risking corruption.

---

## Two-Tier Ingestion Pipeline

EasyWolf splits save file parsing into a container tier (`wolf-parsers`) and a state-stream tier (`wolf-core`):

```mermaid
flowchart TD
    NFile["Save*.sav (Disk / VFS)"] --> NSlice["Contiguous Byte Buffer (&[u8])"]
    NSlice --> NCipher["NativeSaveCipher (wolf-parsers)<br/>20-byte header, checksum, LCG/MT19937, lz4_flex"]
    NCipher --> NDirect["NativeStream & NativeSave::parse (wolf-core)<br/>Linear StateReader into VarTable & records"]
    NDirect --> NReady["Restored Engine State"]
```

- **Contiguous Buffer Ingestion (`NativeSaveCipher`, `wolf-parsers`):** The virtual file system reads the `.sav` file into a contiguous byte buffer (`&[u8]`). `NativeSaveCipher` (`crates/wolf-parsers/src/save_cipher.rs`) strips the 20-byte envelope, verifies the checksum, unwinds the v2 MSVCRT LCG or v3 MT19937 + block-swap mask, and decompresses LZ4 blocks via `lz4_flex`.
- **Single-Pass Stream Decoding (`NativeStream::parse` & `NativeSave::parse`, `wolf-core`):** A hand-written cursor (`StateReader`) walks the decrypted payload in one linear pass with zero per-field OS syscalls.
- **Dense-plus-Sparse Storage (`VarTable<T>`):** Normal, string, and system variable banks store indices `< 10,000` in a contiguous `Vec<Option<T>>` (`DENSE_LIMIT = 10_000`) and higher indices in an `FxHashMap`, preserving sparse saves without unnecessary allocation.
- **Lossless Stream Tree (`NativeStream`):** Unmodified blocks (such as untouched database types or raw picture bytes) are preserved in compact contiguous byte vectors for exact native round-tripping on save.
- **Engine Savestates (`.ewstate`):** Mid-tick interpreter call stacks (`Vec<Frame>`) are serialized separately by `wolf-core`'s `.ewstate` savestate format rather than inside native `.sav` files.

> [!NOTE]
> **Realistic Save/Load Benchmarks:** Reproducible bare-metal save and load timings across realistic v2.x and v3.x production save files will be captured and published during the pre-`v0.1.0` active gameplay benchmark pass.

## Inspecting a Save File Locally

You can inspect and time save decoding directly against any local `.sav` file:

```bash
cargo run --release -p wolf-core --example show_save -- path/to/SaveData01.sav
```

## Atomic Crash-Safe Serialization

Writing game progress to disk must not corrupt existing saves if the process is terminated mid-write (power loss, crash, or mobile OS background kill). EasyWolf uses a two-phase atomic write protocol:

```mermaid
flowchart LR
    VM["1. Event VM State"] --> RAM["2. In-Memory Buffer"]
    RAM --> Temp["3. Temp File (Save01.sav.tmp + flush)"]
    Temp --> Disk["4. Atomic Rename (Save01.sav)"]
```

1. **In-Memory Staging:** The active game state is serialized into a contiguous byte buffer in RAM.
2. **Temporary File Flush:** The buffer is written to a sibling temporary file (`Save*.sav.tmp`) and flushed to disk.
3. **Atomic Replace:** `std::fs::rename` swaps the completed file into place atomically, leaving the previous `.sav` untouched if anything fails before completion (with `.bak` backup retention managed by `SaveStore`).

---

## Next Steps

- **Comparative Baselines:** See [Comparative Benchmark Summary](bench_summary.md).
- **Memory Architecture:** Read [Memory Architecture & Cache Budgets](bench_memory.md).
- **Save Format Details:** Inspect binary headers and state records in [Save & Archive Formats](../reference/formats_saves.md).
