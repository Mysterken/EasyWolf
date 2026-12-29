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

- **Flat OS Handle Counts:** Rendering runs through WGPU or `softbuffer`, not one Win32 GDI drawing object per sprite. In these runs EasyWolf held `13` GDI / `19` to `21` USER handles in Hardware mode and `16` / `19` in Software mode, against `18–24` GDI and `25–26` USER for `Game.exe`.

- **Explicit Cache Ceilings:**
  - **Texture Cache:** LRU budget defaulting to 512 MiB on desktop, 128 MiB on web, and `MemTotal / 16` (read from `/proc/meminfo`, clamped to 96–384 MiB) on Android.
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` effects (32 MiB instead on Android). Short ones are kept decoded (`Arc<[f32]>`); on desktop and Android a long one is kept as its file and decoded as it plays.

## Bare-Metal Windows 11 Memory & Handle Measurements

Measured on 2026-12-25 on Windows 11 Pro (Build 26300): AMD Ryzen 7 5700X (8 cores, 16 threads), 16 GB RAM, Intel Arc B570 (driver `32.0.101.9261`), 2560 × 1440 display at 240 Hz; `N = 5` iterations, mean ± σ, 3 s on the title screen and 24 to 40 s of [scripted play](../benchmarks.md#what-the-scripts-do), commit `0e481fd97f88`. Working Set (WS) is the memory resident in RAM; Private Commit is all the private virtual memory committed. Every sample is in [`benchmark_results.json`](../data/benchmark_results.json).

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

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Dedicated VRAM after the script | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 469.7 ± 0.9 MiB | 404.6 ± 0.5 MiB | 494.8 ± 0.5 MiB | 442.6 ± 1.5 MiB | 75.7 MiB | 22→22 / 26→26 |
| **EasyWolf Hardware (WGPU)** | 268.4 ± 5.3 MiB | 261.8 ± 5.9 MiB | 287.4 ± 5.0 MiB | 463.9 ± 1.8 MiB | 204.7 MiB | 13→13 / 19→19 |
| **EasyWolf Software (`--renderer software`)** | 195.6 ± 0.5 MiB | 190.6 ± 0.5 MiB | 207.1 ± 0.6 MiB | 181.0 ± 0.8 MiB | — *(CPU only)* | 16→16 / 19→19 |

  </div>

  <div id="bench-mem-madfather" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Dedicated VRAM after the script | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 131.1 ± 2.5 MiB | 159.7 ± 2.5 MiB | 187.0 ± 6.8 MiB | 173.7 ± 0.6 MiB | 76.0 MiB | 18→21 / 25→26 |
| **EasyWolf Hardware (WGPU)** | 143.7 ± 5.4 MiB | 238.7 ± 4.8 MiB | 243.0 ± 5.2 MiB | 423.5 ± 1.6 MiB | 194.1 MiB | 13→13 / 19→19 |
| **EasyWolf Software (`--renderer software`)** | 87.7 ± 0.2 MiB | 163.8 ± 0.4 MiB | 179.2 ± 0.2 MiB | 143.0 ± 0.5 MiB | — *(CPU only)* | 16→16 / 19→19 |

  </div>

  <div id="bench-mem-sample" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Dedicated VRAM after the script | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 123.7 ± 0.3 MiB | 138.2 ± 3.6 MiB | 142.5 ± 0.3 MiB | 162.1 ± 0.6 MiB | 86.8 MiB | 21→24 / 26→26 |
| **EasyWolf Hardware (WGPU)** | 133.9 ± 5.9 MiB | 148.3 ± 5.7 MiB | 161.2 ± 6.5 MiB | 271.3 ± 2.1 MiB | 131.5 MiB | 13→13 / 19→21 |
| **EasyWolf Software (`--renderer software`)** | 75.8 ± 0.1 MiB | 81.8 ± 0.5 MiB | 84.2 ± 0.6 MiB | 60.1 ± 0.8 MiB | — *(CPU only)* | 16→16 / 19→19 |

  </div>
</div>

> [!NOTE]
> **Working Set, Private Commit, and VRAM in Hardware WGPU Mode:**
> - **Hardware mode:** Swapchain buffers, staging buffers and driver state come on top of the game's own data. On Rewot.16 the working set is still 35% below `Game.exe` during play (`262` against `405 MiB`), but on Mad Father it is 49% above (`239` against `160 MiB`).
> - **Software mode:** `--renderer software` avoids the graphics driver. Its peak working set is 4% to 58% below `Game.exe`, and its private commit 18% to 63% below.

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
