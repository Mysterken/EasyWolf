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

- **Flat OS Handle Counts:** Rendering runs through WGPU or `softbuffer` rather than per-sprite Win32 GDI drawing objects. On Windows 11, EasyWolf allocates a constant `13` GDI / `17` USER handles in Hardware mode (`16` GDI / `18` USER in Software mode) that stay unchanged between the 3 s idle window and the 8 s active window—below `Game.exe`'s `17–24` GDI and `19–40` USER handles during active gameplay.

- **Explicit Cache Ceilings:**
  - **Texture Cache:** LRU budget defaulting to 512 MiB on desktop, 128 MiB on web, and `MemTotal / 16` (read from `/proc/meminfo`, clamped to 96–384 MiB) on Android.
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **PCM Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` decoded sound effects (`Arc<[f32]>`).

## Bare-Metal Windows 11 Memory & Handle Measurements

Measured on bare-metal Windows 11 Pro (Build 26300) with an AMD Ryzen 7 4800H, integrated AMD Radeon Graphics (240 Hz active display; selected by EasyWolf's default `--gpu-power low` DirectX 12 path), and NVIDIA GeForce RTX 3060 Laptop GPU (`N = 5` iterations, Mean ± σ, 3.0 s idle + 8.0 s replayed gameplay input, commit `a1f0f9584a1a`). Working Set (WS) is resident physical RAM; Private Commit is total committed private virtual memory. Full per-iteration samples are recorded in [`benchmark_results.json`](../data/benchmark_results.json).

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
| **Official `Game.exe` (Win32)** | 451.4 ± 16.4 MiB | 393.3 ± 16.1 MiB | 482.9 ± 16.3 MiB | 414.8 ± 14.1 MiB | **117.0 ± 0.0 MiB** | 22→22 / 39→39 |
| **EasyWolf Hardware (WGPU)** | 312.5 ± 6.5 MiB | 372.0 ± 6.2 MiB | 397.7 ± 5.1 MiB | 489.6 ± 3.5 MiB | 127.6 ± 0.0 MiB | **13→13 / 17→17** |
| **EasyWolf Software (`--renderer software`)** | **184.2 ± 0.8 MiB** | **174.7 ± 0.4 MiB** | **194.9 ± 0.3 MiB** | **168.5 ± 0.5 MiB** | — *(CPU only)* | 16→16 / 18→18 |

  </div>

  <div id="bench-mem-madfather" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 113.4 ± 2.0 MiB | 136.2 ± 2.2 MiB | 166.3 ± 2.2 MiB | 142.0 ± 1.3 MiB | **51.5 ± 0.0 MiB** | 18→17 / 19→19 |
| **EasyWolf Hardware (WGPU)** | 164.3 ± 0.1 MiB | 207.1 ± 0.5 MiB | 212.7 ± 0.4 MiB | 314.2 ± 1.4 MiB | 143.3 ± 0.0 MiB | **13→13 / 17→17** |
| **EasyWolf Software (`--renderer software`)** | **60.3 ± 0.1 MiB** | **71.7 ± 0.4 MiB** | **74.7 ± 1.4 MiB** | **53.7 ± 1.6 MiB** | — *(CPU only)* | 16→16 / 18→18 |

  </div>

  <div id="bench-mem-sample" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 112.0 ± 16.7 MiB | 142.8 ± 16.5 MiB | 143.2 ± 16.5 MiB | 124.7 ± 14.6 MiB | **35.1 ± 0.0 MiB** | 21→24 / 39→40 |
| **EasyWolf Hardware (WGPU)** | 167.4 ± 1.8 MiB | 182.7 ± 3.0 MiB | 185.2 ± 2.8 MiB | 277.3 ± 4.4 MiB | 127.3 ± 0.0 MiB | **13→13 / 17→17** |
| **EasyWolf Software (`--renderer software`)** | **60.8 ± 0.3 MiB** | **64.2 ± 0.6 MiB** | **65.8 ± 0.7 MiB** | **42.3 ± 1.1 MiB** | — *(CPU only)* | 16→16 / 18→18 |

  </div>
</div>

> [!NOTE]
> **Working Set, Private Commit, and VRAM in Hardware WGPU Mode:**
> - **DirectX 12 + Low-Power GPU Baseline:** On Windows, EasyWolf selects DirectX 12 first with `--gpu-power low` and `wgpu::MemoryHints::MemoryUsage`, targeting the integrated GPU on dual-GPU laptops. Swapchain targets, descriptor heaps, staging buffers, and driver state add ~127–143 MiB of dedicated VRAM across all three titles, while Hardware stays 18% below `Game.exe`'s Peak Working Set (`397.7` vs `482.9 MiB`) and 5% below its Active Working Set (`372.0` vs `393.3 MiB`) on heavyweight Rewot.16.
> - **Unified Memory vs. Software Mode:** Because an integrated GPU shares system RAM with the CPU, Hardware Peak Working Set sits above `Game.exe` on lightweight/medium titles (`+28%` on Mad Father, `+29%` on Official Sample). When minimizing RAM footprint matters most, `--renderer software` avoids GPU driver overhead completely and stays **54% to 60%** below `Game.exe`'s Peak Working Set and **59% to 66%** below its Active Private Commit on every tested title.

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
