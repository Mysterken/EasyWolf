# Save State Pipeline

How EasyWolf decodes native WOLF RPG `.sav` files in a single linear pass, measured CLI deserialization timings on real v2.x and v3.x saves, and atomic rename disk writes.

---

## Two-Tier Ingestion Pipeline

EasyWolf splits save file parsing into a container tier (`wolf-parsers`) and a state-stream tier (`wolf-core`):

```mermaid
flowchart TD
    NFile["SaveData*.sav (Disk / VFS)"] --> NSlice["Contiguous Byte Buffer (u8 slice)"]
    NSlice --> NCipher["NativeSaveCipher (wolf-parsers)<br/>20-byte header, checksum, LCG/MT19937, lz4_flex"]
    NCipher --> NDirect["NativeStream & NativeSave::parse (wolf-core)<br/>Linear StateReader into VarTable & records"]
    NDirect --> NReady["Restored Engine State"]
```

- **Contiguous Buffer Ingestion (`NativeSaveCipher`, `wolf-parsers`):** The virtual file system reads the `.sav` file into a contiguous byte buffer (`&[u8]`). `NativeSaveCipher` (`crates/wolf-parsers/src/save_cipher.rs`) strips the 20-byte container header, verifies the checksum, unwinds the v2 MSVCRT linear congruential generator (LCG) or v3 MT19937 + block-swap cipher, and decompresses LZ4 blocks via `lz4_flex`.

- **Single-Pass Stream Decoding (`NativeStream::parse` & `NativeSave::parse`, `wolf-core`):** A cursor (`StateReader`) walks the decrypted payload in one linear pass without per-field OS syscalls.

- **Dense-plus-Sparse Storage (`VarTable<T>`):** WOLF RPG's normal, string, and system variable arrays store indices `< 10,000` in a contiguous `Vec<Option<T>>` (`DENSE_LIMIT = 10_000`) and higher indices in an `FxHashMap`, preserving sparse saves without unnecessary allocation.

- **Lossless Stream Tree (`NativeStream`):** Unmodified database tables and picture state blocks stay in compact contiguous byte vectors so re-saving preserves exact native structure.

- **Separate Savestate Format (`.ewstate`):** Mid-tick interpreter call stacks are stored separately in EasyWolf's `.ewstate` quick-savestate format rather than inside native `.sav` files.

## Measured Save Deserialization Timings

Measured across `N = 30` warm-cache invocations of `target/release/examples/show_save` on the reference Ryzen 7 4800H host (WSL2 Linux, commit `a1f0f9584a1a`, `rustc 1.100.0`). Values reflect full end-to-end CLI wall-clock time—including WSL2 OS process spawn, file read, `NativeSaveCipher` decryption/decompression, and `NativeSave::parse` stream decoding—rather than isolated in-memory parsing (raw samples are stored in [`benchmark_results.json`](../data/benchmark_results.json)):

| Title & Save File | Format Era | File Size | Median | Mean ± σ | P95 | P99 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Rewot.16** (`SaveData02.sav`) | WOLF v3.634 (3-pass UTF-8) | 240,224 B | **11.09 ms** | 11.77 ± 1.74 ms | 15.79 ms | 16.87 ms |
| **Mad Father Freeware** (`SaveData01.sav`) | WOLF v2.x (LCG) | 58,622 B | **4.40 ms** | 4.45 ± 0.85 ms | 5.18 ms | 8.07 ms |
| **Official Sample** (`SaveData01.sav`) | WOLF v3.691 (MT19937 + LZ4) | 15,204 B | **8.68 ms** | 9.01 ± 1.71 ms | 9.55 ms | 17.76 ms |

The v3.691 sample save is smaller on disk because it is LZ4-compressed, while decoding runs MT19937 unmasking, LZ4 decompression, and an expanded v3 database stream. Rewot.16's three-pass `SaveData02.sav` stores its large UTF-8 changeable database uncompressed (`240,224` B) and decodes in roughly `11 ms` end-to-end.

> [!NOTE]
> **Measurement Scope:** Official `Game.exe` does not expose an external CLI hook for isolated save-parse timing, so `Game.exe` save deserialization is omitted rather than estimated.

## Inspecting a Save File Locally

You can inspect and time save decoding directly against any local `.sav` file:

```bash
cargo run --release -p wolf-core --example show_save -- path/to/SaveData01.sav
```

## Atomic Rename Serialization

Writing game progress to disk must not leave a half-written `.sav` file if the process exits mid-write (crash or mobile OS background kill). EasyWolf stages writes through a sibling temporary file before replacing the target:

```mermaid
flowchart LR
    VM["1. Event VM State"] --> RAM["2. In-Memory Buffer"]
    RAM --> Temp["3. Temp File (SaveData01.sav.tmp + flush)"]
    Temp --> Disk["4. Atomic Rename (SaveData01.sav)"]
```

1. **In-Memory Staging:** The active game state is serialized into a contiguous byte buffer in RAM.

2. **Temporary File Flush:** The buffer is written to a sibling temporary file (`SaveData*.sav.tmp`) and flushed to the OS buffer.

3. **Atomic Replace:** `std::fs::rename` swaps the completed file into place atomically, keeping the previous `.sav` intact if writing fails before completion (with `.bak` backup retention managed by `SaveStore`).

---

## Next Steps

- **Comparative Baselines:** See [Comparative Benchmark Summary](bench_summary.md).

- **Memory Architecture:** Read [Memory Architecture & Cache Budgets](bench_memory.md).

- **Save Format Details:** Inspect binary headers and state records in [Save & Archive Formats](../reference/formats_saves.md).
