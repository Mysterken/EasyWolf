# Memory Architecture & Cache Budgets

Bare-metal Windows 11 memory measurements across idle and active gameplay, paired with EasyWolf's Rust RAII resource lifecycle and bounded cache ceilings.

---

## Deterministic Resource Lifecycle

EasyWolf pairs Rust ownership with explicit cache ceilings so runtime caches cannot grow unbounded:

```mermaid
flowchart TD
    Load["Map & Asset Load"] --> Owned["Rust Ownership & Drop<br/>Previous map layers freed on transition"]
    Load --> TexLRU["Bounded Texture LRU Cache<br/>512 MiB desktop / 128 MiB web / 96-384 MiB Android"]
    Load --> AudCap["Capacity-Capped Audio Caches<br/>64 decoded SFX (Arc f32 slices) / 4 BGM tracks (Arc u8 slices)"]
    Owned --> Plateau["Bounded Cache Footprint"]
    TexLRU --> Plateau
    AudCap --> Plateau
```

- **Deterministic Map Cleanup:** On map transitions, previous map tile arrays, collision bitmasks, and compiled map event commands are dropped immediately through Rust's `Drop` implementation.

- **Flat OS Handle Counts:** Rendering runs through WGPU or `softbuffer` rather than per-sprite Win32 GDI drawing objects. On Windows 11, EasyWolf allocates a constant `13` GDI / `17` USER handles in Hardware mode (`16` GDI / `18` USER in Software mode) that stay unchanged between the 3 s idle window and the 8 s active window—below `Game.exe`'s `18–27` GDI and `20–40` USER handles on every tested title.

- **Explicit Cache Ceilings:**
  - **Texture Cache:** LRU budget defaulting to 512 MiB on desktop, 128 MiB on web, and `MemTotal / 16` (read from `/proc/meminfo`, clamped to 96–384 MiB) on Android.
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **PCM Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` decoded sound effects (`Arc<[f32]>`).

## Bare-Metal Windows 11 Memory & Handle Measurements

Measured on bare-metal Windows 11 Pro (Build 26300) with an AMD Ryzen 7 4800H, integrated AMD Radeon Graphics (240 Hz active display; selected by EasyWolf's default `--gpu-power low` DirectX 12 path), and NVIDIA GeForce RTX 3060 Laptop GPU (`N = 5` iterations, Mean ± σ, 3.0 s idle + 8.0 s replayed gameplay input, commit `303ec564ac50`). Working Set (WS) is resident physical RAM; Private Commit is total committed private virtual memory. Full per-iteration samples are recorded in [`benchmark_results.json`](../data/benchmark_results.json).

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

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 452.6 ± 17.1 MiB | 483.5 ± 17.1 MiB | 484.7 ± 16.9 MiB | 515.9 ± 15.4 MiB | **86.7 ± 0.0 MiB** | 22→27 / 39→39 |
| **EasyWolf Hardware (WGPU)** | 313.0 ± 6.7 MiB | 369.5 ± 8.1 MiB | 380.3 ± 6.7 MiB | 460.1 ± 3.4 MiB | 127.6 ± 0.0 MiB | **13→13 / 17→17** |
| **EasyWolf Software (`--renderer software`)** | **183.6 ± 0.7 MiB** | **187.4 ± 0.3 MiB** | **188.7 ± 0.2 MiB** | **167.9 ± 0.7 MiB** | — *(CPU only)* | 16→16 / 18→18 |

  </div>

  <div id="bench-mem-madfather" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 113.6 ± 2.0 MiB | 112.3 ± 2.3 MiB | 132.0 ± 2.2 MiB | 110.7 ± 0.8 MiB | **29.5 ± 0.5 MiB** | 18→18 / 20→20 |
| **EasyWolf Hardware (WGPU)** | 163.8 ± 0.7 MiB | 159.3 ± 0.7 MiB | 166.3 ± 1.7 MiB | 234.3 ± 0.6 MiB | 111.2 ± 0.0 MiB | **13→13 / 17→17** |
| **EasyWolf Software (`--renderer software`)** | **60.4 ± 0.1 MiB** | **61.0 ± 0.1 MiB** | **63.7 ± 0.2 MiB** | **41.2 ± 0.2 MiB** | — *(CPU only)* | 16→16 / 18→18 |

  </div>

  <div id="bench-mem-sample" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 111.8 ± 16.5 MiB | 142.4 ± 16.4 MiB | 142.8 ± 16.4 MiB | 124.4 ± 14.5 MiB | **35.1 ± 0.0 MiB** | 21→24 / 39→40 |
| **EasyWolf Hardware (WGPU)** | 166.3 ± 0.4 MiB | 180.5 ± 1.0 MiB | 182.9 ± 1.0 MiB | 272.6 ± 2.7 MiB | 127.3 ± 0.0 MiB | **13→13 / 17→17** |
| **EasyWolf Software (`--renderer software`)** | **61.1 ± 0.5 MiB** | **64.0 ± 0.4 MiB** | **65.6 ± 0.3 MiB** | **42.0 ± 0.6 MiB** | — *(CPU only)* | 16→16 / 18→18 |

  </div>
</div>

> [!NOTE]
> **Working Set, Private Commit, and VRAM in Hardware WGPU Mode:**
> - **DirectX 12 + Low-Power GPU Baseline:** On Windows, EasyWolf selects DirectX 12 first with `--gpu-power low` and `wgpu::MemoryHints::MemoryUsage`, targeting the integrated GPU on dual-GPU laptops. Swapchain targets, descriptor heaps, staging buffers, and driver state add ~111–128 MiB of dedicated VRAM across all three titles, while Hardware stays 22% below `Game.exe`'s Peak Working Set (`380.3` vs `484.7 MiB`) and below its Active Private Commit (`460.1` vs `515.9 MiB`) on heavyweight Rewot.16.
> - **Unified Memory vs. Software Mode:** Because an integrated GPU shares system RAM with the CPU, Hardware Peak Working Set sits above `Game.exe` on lightweight/medium titles (`+26%` on Mad Father, `+28%` on Official Sample). When minimizing RAM footprint matters most, `--renderer software` avoids GPU driver overhead completely and stays **52% to 61%** below `Game.exe`'s Peak Working Set and **63% to 67%** below its Active Private Commit on every tested title.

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
