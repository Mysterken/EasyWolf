# Save State Pipeline

How EasyWolf decodes native WOLF RPG `.sav` files in a single linear pass, load and write timings on real v2.x and v3.x saves, and how a save is written so that a crash does not lose the old one.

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

## Load and Write Timings

Taken on 2026-12-25 on Windows 11 Pro (AMD Ryzen 7 5700X, NTFS), at commit `0e481fd97f88`, on copies of saves from the three games: `N = 30` runs inside one process. Load is reading the file and decoding it. Write is what the engine does with a finished save: write a temporary file, flush it to the disk and rename it over the old one. It does not include building the save in memory.

| Title & Save File | File Size | Load Median | Load P95 | Write Median | Write P95 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Official Sample** (`SaveData01.sav`) | 14,898 B | **3.54 ms** | 4.23 ms | **3.81 ms** | 4.04 ms |
| **Rewot.16** (`SaveData02.sav`) | 15,556 B | **3.48 ms** | 4.13 ms | **3.82 ms** | 4.14 ms |
| **Mad Father Freeware** (`AutoSave.sav`) | 58,229 B | **3.65 ms** | 4.25 ms | **5.83 ms** | 7.01 ms |

Writing takes longer than loading, by a few tenths of a millisecond on the two small saves and about 2 ms on the larger one. These times depend on the drive.

## Older Load Timings (WSL2, not measured again)

Taken on 2026-12-14 on another computer (AMD Ryzen 7 4800H laptop, WSL2 Linux, commit `520153bd1052`, `rustc 1.100.0`) across `N = 30` warm-cache runs of `target/release/examples/show_save`. Do not compare them with the Windows figures above, which time something different. Values reflect full end-to-end CLI wall-clock time—including WSL2 OS process spawn, file read, `NativeSaveCipher` decryption/decompression, and `NativeSave::parse` stream decoding—rather than isolated in-memory parsing (raw samples are stored in [`benchmark_results.json`](../data/benchmark_results.json)):

| Title & Save File | Format Era | File Size | Median | Mean ± σ | P95 | P99 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Rewot.16** (`SaveData02.sav`) | WOLF v3.634 (3-pass UTF-8) | 240,224 B | **11.09 ms** | 11.77 ± 1.74 ms | 15.79 ms | 16.87 ms |
| **Mad Father Freeware** (`SaveData01.sav`) | WOLF v2.x (LCG) | 58,622 B | **4.40 ms** | 4.45 ± 0.85 ms | 5.18 ms | 8.07 ms |
| **Official Sample** (`SaveData01.sav`) | WOLF v3.691 (MT19937 + LZ4) | 15,204 B | **8.68 ms** | 9.01 ± 1.71 ms | 9.55 ms | 17.76 ms |

> [!NOTE]
> **Measurement Scope:** Official `Game.exe` does not expose an external CLI hook for isolated save-parse timing, so `Game.exe` save deserialization is omitted rather than estimated.

## Inspecting a Save File Locally

You can inspect and time save decoding directly against any local `.sav` file:

```bash
cargo run --release -p wolf-core --example show_save -- path/to/SaveData01.sav
```

## Atomic Rename Serialization

A process that stops in the middle of a write (a crash, or a phone closing the app) must not leave half a `.sav` file. EasyWolf writes a temporary file next to the save and renames it over the old one:

```mermaid
flowchart LR
    VM["1. Event VM State"] --> RAM["2. In-Memory Buffer"]
    RAM --> Temp["3. Temporary File, flushed to disk"]
    Temp --> Disk["4. Rename over SaveData01.sav"]
```

1. **In memory:** The game state is serialized into one byte buffer.

2. **Temporary file:** The buffer is written to `.SaveData01.sav.ew-tmp` and flushed to the disk (`sync_all`).

3. **Rename:** `std::fs::rename` puts the finished file in place. If a step fails before that, the old save is untouched.

Where the rename cannot do what writing over the file would, for example when another program holds the save open or the file is read-only, EasyWolf writes over the file instead.

---

## Next Steps

- **Comparative Baselines:** See [Comparative Benchmark Summary](bench_summary.md).

- **Memory Architecture:** Read [Memory Architecture & Cache Budgets](bench_memory.md).

- **Save Format Details:** Inspect binary headers and state records in [Save & Archive Formats](../reference/formats_saves.md).
