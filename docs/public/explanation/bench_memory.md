# Memory Architecture & Cache Budgets

Bare-metal Windows 11 memory measurements across idle and active gameplay, paired with EasyWolf's Rust RAII resource lifecycle and bounded cache ceilings.

---

## Deterministic Resource Lifecycle

EasyWolf pairs Rust ownership with explicit cache ceilings so runtime caches cannot grow unbounded:

```mermaid
flowchart TD
    Load["Map & Asset Load"] --> Owned["Rust Ownership & Drop<br/>Previous map layers freed on transition"]
    Load --> TexLRU["Bounded Texture LRU Cache<br/>512 MiB desktop / 128 MiB web / 96-384 MiB Android"]
    Load --> AudCap["Capacity-Capped Audio Caches<br/>64 SFX (long ones kept encoded on desktop) / 4 BGM tracks (Arc u8 slices)"]
    Owned --> Plateau["Bounded Cache Footprint"]
    TexLRU --> Plateau
    AudCap --> Plateau
```

- **Deterministic Map Cleanup:** On map transitions, previous map tile arrays, collision bitmasks, and compiled map event commands are dropped immediately through Rust's `Drop` implementation.

- **Flat OS Handle Counts:** Rendering runs through WGPU or `softbuffer`, not one Win32 GDI drawing object per sprite. In these runs EasyWolf held `13` GDI / `18` USER handles in Hardware mode and `16` / `19` in Software mode, against `18–24` GDI and `27–29` USER for `Game.exe`.

- **Explicit Cache Ceilings:**
  - **Texture Cache:** LRU budget defaulting to 512 MiB on desktop, 128 MiB on web, and `MemTotal / 16` (read from `/proc/meminfo`, clamped to 96–384 MiB) on Android.
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` effects (32 MiB instead on Android). Short ones are kept decoded (`Arc<[f32]>`); on desktop and Android a long one is kept as its file and decoded as it plays.

## Bare-Metal Windows 11 Memory & Handle Measurements

Measured on 2026-12-29 on Windows 11 Pro (Build 26300): AMD Ryzen 7 5700X (8 cores, 16 threads), 16 GB RAM, Intel Arc B570 (driver `32.0.101.9261`), 2560 × 1440 display at 240 Hz; `N = 5` iterations, mean ± σ, 3 s on the title screen and 24 to 40 s of [scripted play](../benchmarks.md#what-the-scripts-do), commit `661928c226de` (version 0.2.0). Working Set (WS) is the memory resident in RAM; Private Commit is all the private virtual memory committed. Every sample is in [`benchmark_results.json`](../data/benchmark_results.json).

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-mem-rewot" role="tab" aria-selected="true">
      <span class="bench-pill-title">Rewot.16 (v3.634)</span>
      <span class="bench-pill-sub">Heavyweight RPG · 591 Image Assets</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-mem-madfather" role="tab" aria-selected="false">
      <span class="bench-pill-title">Mad Father Freeware (v2.x)</span>
      <span class="bench-pill-sub">Encrypted Data.wolf · 340 Image Assets</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-mem-sample" role="tab" aria-selected="false">
      <span class="bench-pill-title">Official Sample (v3.691)</span>
      <span class="bench-pill-sub">Lightweight Baseline · 83 Image Assets</span>
    </button>
  </div>

  <div id="bench-mem-rewot" class="bench-table-panel active" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Dedicated VRAM, peak in play | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 469.7 ± 0.8 MiB | 404.9 ± 0.5 MiB | 495.1 ± 0.3 MiB | 443.0 ± 1.0 MiB | 88.9 MiB | 22→22 / 29→29 |
| **EasyWolf Hardware (WGPU)** | 262.4 ± 1.3 MiB | 257.8 ± 1.3 MiB | 277.6 ± 1.4 MiB | 338.8 ± 1.6 MiB | 88.2 MiB | 13→13 / 18→18 |
| **EasyWolf Software (`--renderer software`)** | 197.7 ± 0.2 MiB | 193.3 ± 0.6 MiB | 209.8 ± 0.7 MiB | 183.8 ± 0.7 MiB | — *(CPU only)* | 16→16 / 19→19 |

  </div>

  <div id="bench-mem-madfather" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Dedicated VRAM, peak in play | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 131.2 ± 2.5 MiB | 160.0 ± 2.4 MiB | 183.6 ± 2.4 MiB | 174.6 ± 0.5 MiB | 80.3 MiB | 18→21 / 27→28 |
| **EasyWolf Hardware (WGPU)** | 142.5 ± 0.9 MiB | 179.6 ± 1.5 MiB | 188.0 ± 1.2 MiB | 243.6 ± 3.9 MiB | 71.5 MiB | 13→13 / 18→18 |
| **EasyWolf Software (`--renderer software`)** | 89.0 ± 0.2 MiB | 118.4 ± 1.8 MiB | 120.9 ± 1.8 MiB | 98.0 ± 0.9 MiB | — *(CPU only)* | 16→16 / 19→19 |

  </div>

  <div id="bench-mem-sample" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Dedicated VRAM, peak in play | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 123.9 ± 0.4 MiB | 139.9 ± 0.4 MiB | 142.8 ± 0.7 MiB | 161.3 ± 1.4 MiB | 86.8 MiB | 21→24 / 29→29 |
| **EasyWolf Hardware (WGPU)** | 132.1 ± 1.4 MiB | 146.6 ± 2.2 MiB | 149.5 ± 1.3 MiB | 184.9 ± 5.0 MiB | 43.4 MiB | 13→13 / 18→18 |
| **EasyWolf Software (`--renderer software`)** | 77.3 ± 0.2 MiB | 83.2 ± 0.1 MiB | 85.7 ± 0.1 MiB | 61.0 ± 0.4 MiB | — *(CPU only)* | 16→16 / 19→19 |

  </div>
</div>

> [!NOTE]
> **Working Set, Private Commit, and VRAM in Hardware WGPU Mode:**
> - **Hardware mode:** Driver state and the buffers shared with the graphics card come on top of the game's own data. On Rewot.16 the working set is 36% below `Game.exe` during play (`258` against `405 MiB`), but on Mad Father it is 12% above (`180` against `160 MiB`) and on the sample game 5% above (`147` against `140 MiB`).
> - **Software mode:** `--renderer software` avoids the graphics driver. Its peak working set is 34% to 58% below `Game.exe`, and its private commit 44% to 62% below.

## Map Transition Lifecycle and Texture Eviction

During map transitions, EasyWolf balances cache reuse against immediate deallocation:

1. **Freed Immediately:**
   - Previous map tile arrays and collision grid bitmasks.
   - Map-local event command lists, page trigger conditions, and local strings.
   - Temporary screen transition surface buffers.

2. **Retained Under Budget:**
   - Shared tileset texture atlases across maps (subject to the LRU byte ceiling).
   - Font glyph caches and common UI window skins.
   - Global common event definitions and system variable stores.

3. **LRU Eviction & Pinning:**
   - When total cached textures exceed the platform budget during a load, unreferenced sprites, panoramas, and picture images are evicted oldest-first.
   - Active map tilesets and currently displayed picture layers are pinned while on screen.

---

## Next Steps

- **Comparative Baselines:** Review startup, CPU, and pacing measurements in [Comparative Benchmark Summary](bench_summary.md).

- **Save Pipeline:** Explore save deserialization timings and atomic writes in [Save State Pipeline](bench_saves.md).

- **Telemetry HUD:** Monitor live cache budgets and frame metrics in [Diagnostics HUD & Telemetry](../reference/diagnostics_hud.md).

- **Compositing Engine:** Understand picture layers and texture management in [wolf-render Architecture](internals_render.md).
