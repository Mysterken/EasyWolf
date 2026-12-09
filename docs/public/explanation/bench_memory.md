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

- **Flat OS Handle Counts:** Rendering runs through WGPU or `softbuffer` rather than per-sprite Win32 GDI drawing objects. On Windows 11, EasyWolf allocates a constant `13` GDI / `15` USER handles in Hardware mode (`16` GDI / `16` USER in Software mode) that stay unchanged between the 3 s idle window and the 8 s active window—below `Game.exe`'s `18–24` GDI and `20–40` USER handles on every tested title.

- **Explicit Cache Ceilings:**
  - **Texture Cache:** LRU budget defaulting to 512 MiB on desktop, 128 MiB on web, and `MemTotal / 16` (read from `/proc/meminfo`, clamped to 96–384 MiB) on Android.
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **PCM Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` decoded sound effects (`Arc<[f32]>`).

## Bare-Metal Windows 11 Memory & Handle Measurements

Measured on bare-metal Windows 11 Pro (Build 26300) with an AMD Ryzen 7 4800H, integrated AMD Radeon Graphics (240 Hz active display; selected by EasyWolf's default `--gpu-power low` DirectX 12 path), and NVIDIA GeForce RTX 3060 Laptop GPU (`N = 5` iterations, Mean ± σ, 3.0 s idle + 8.0 s active scripted gameplay, commit `99005a06abc7`). Working Set (WS) is resident physical RAM; Private Commit is total committed private virtual memory. Full per-iteration samples are recorded in [`benchmark_results.json`](../data/benchmark_results.json).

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
| **Official `Game.exe` (Win32)** | 445.8 ± 17.1 MiB | 411.8 ± 16.6 MiB | 479.5 ± 15.2 MiB | 487.1 ± 15.1 MiB | 108.0 ± 0.0 MiB | 21→23 / 39→40 |
| **EasyWolf Hardware (WGPU)** | 433.0 ± 19.1 MiB | 429.0 ± 8.2 MiB | 502.3 ± 9.7 MiB | 548.1 ± 6.7 MiB | **95.7 ± 0.0 MiB** | **13→13 / 15→15** |
| **EasyWolf Software (`--renderer software`)** | **215.1 ± 0.6 MiB** | **208.9 ± 1.1 MiB** | **266.7 ± 3.3 MiB** | **231.4 ± 3.5 MiB** | — *(CPU only)* | 16→16 / 16→16 |

  </div>

  <div id="bench-mem-madfather" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 111.5 ± 2.3 MiB | 142.0 ± 3.4 MiB | 176.3 ± 4.0 MiB | 151.9 ± 1.7 MiB | **57.5 ± 0.0 MiB** | 18→21 / 20→20 |
| **EasyWolf Hardware (WGPU)** | 173.9 ± 0.6 MiB | 245.1 ± 15.3 MiB | 250.8 ± 15.2 MiB | 322.7 ± 5.3 MiB | 101.8 ± 14.3 MiB | **13→13 / 15→15** |
| **EasyWolf Software (`--renderer software`)** | **78.4 ± 0.1 MiB** | **91.9 ± 0.1 MiB** | **97.5 ± 0.1 MiB** | **80.2 ± 0.1 MiB** | — *(CPU only)* | 16→16 / 16→16 |

  </div>

  <div id="bench-mem-sample" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 111.3 ± 17.1 MiB | 136.5 ± 16.2 MiB | 141.1 ± 17.8 MiB | 122.5 ± 15.9 MiB | **37.6 ± 0.0 MiB** | 21→24 / 39→40 |
| **EasyWolf Hardware (WGPU)** | 187.5 ± 14.1 MiB | 212.8 ± 14.3 MiB | 219.1 ± 14.2 MiB | 300.3 ± 0.9 MiB | 120.9 ± 14.3 MiB | **13→13 / 15→15** |
| **EasyWolf Software (`--renderer software`)** | **84.7 ± 3.8 MiB** | **87.4 ± 0.3 MiB** | **90.4 ± 0.3 MiB** | **73.5 ± 0.3 MiB** | — *(CPU only)* | 16→16 / 16→16 |

  </div>
</div>

> [!NOTE]
> **Working Set, Private Commit, and VRAM in Hardware WGPU Mode:**
> - **DirectX 12 + Low-Power GPU Baseline:** On Windows, EasyWolf selects DirectX 12 first with `--gpu-power low` and `wgpu::MemoryHints::MemoryUsage`, targeting the integrated GPU on dual-GPU laptops. Swapchain targets, descriptor heaps, staging buffers, and driver state add a fixed ~95–121 MiB of dedicated VRAM and `300.3–322.7 MiB` of Private Commit on lightweight/medium titles (falling below `Game.exe`'s dedicated VRAM on heavyweight Rewot.16: `95.7` vs `108.0 MiB`).
> - **Unified Memory vs. Software Mode:** Because an integrated GPU shares system RAM with the CPU, Hardware Peak Working Set sits above `Game.exe` on all three titles (`+5%` on Rewot.16, `+42%` on Mad Father, `+55%` on Official Sample). When minimizing RAM footprint matters most, `--renderer software` avoids GPU driver overhead completely and stays 36–45% below `Game.exe`'s Peak Working Set and 40–52% below its Active Private Commit on every tested title.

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
