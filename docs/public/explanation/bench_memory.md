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

- **Flat OS Handle Counts:** Rendering runs through WGPU or `softbuffer` rather than per-sprite Win32 GDI drawing objects. On Windows 11, `winit` and platform windowing allocate a constant `16–17` GDI handles (`20–27` USER handles) that remain unchanged between the 3 s idle window and the 8 s active window.

- **Explicit Cache Ceilings:**
  - **Texture Cache:** LRU budget defaulting to 512 MiB on desktop, 128 MiB on web, and `MemTotal / 16` (read from `/proc/meminfo`, clamped to 96–384 MiB) on Android.
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **PCM Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` decoded sound effects (`Arc<[f32]>`).

## Bare-Metal Windows 11 Memory & Handle Measurements

Measured on bare-metal Windows 11 Pro (Build 26300) with an AMD Ryzen 7 4800H and NVIDIA GeForce RTX 3060 Laptop GPU (`N = 5` iterations, Mean ± σ, 3.0 s idle + 8.0 s active scripted gameplay). Working Set (WS) is resident physical RAM; Private Commit is total committed private virtual memory. Full per-iteration samples are recorded in [`benchmark_results.json`](../data/benchmark_results.json).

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
| **Official `Game.exe` (Win32)** | 454.2 ± 0.8 MiB | 419.7 ± 0.9 MiB | 470.5 ± 0.7 MiB | 454.8 ± 30.4 MiB | **76.0 ± 1.2 MiB** | 21→25 / 26→27 |
| **EasyWolf Hardware (WGPU)** | 346.4 ± 0.7 MiB | 359.6 ± 1.2 MiB | 437.8 ± 2.1 MiB | 618.6 ± 3.1 MiB | 202.1 ± 0.0 MiB | 17→17 / 27→27 |
| **EasyWolf Software (`--renderer software`)** | **224.2 ± 0.7 MiB** | **230.8 ± 1.7 MiB** | **288.8 ± 3.0 MiB** | **237.7 ± 3.4 MiB** | — *(CPU only)* | **16→16 / 20→20** |

  </div>

  <div id="bench-mem-madfather" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 102.8 ± 2.9 MiB | 128.4 ± 2.7 MiB | 160.3 ± 2.6 MiB | 129.6 ± 0.9 MiB | **48.6 ± 0.0 MiB** | 19→22 / 20→20 |
| **EasyWolf Hardware (WGPU)** | 228.6 ± 2.7 MiB | 303.4 ± 2.6 MiB | 311.2 ± 2.4 MiB | 476.7 ± 0.7 MiB | 178.6 ± 0.0 MiB | 17→17 / 27→27 |
| **EasyWolf Software (`--renderer software`)** | **100.7 ± 0.1 MiB** | **113.4 ± 0.2 MiB** | **119.2 ± 0.2 MiB** | **85.9 ± 0.4 MiB** | — *(CPU only)* | **16→16 / 20→20** |

  </div>

  <div id="bench-mem-sample" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle WS | Active WS | Peak WS | Active Private Commit | Active Dedicated VRAM | GDI / USER (Idle → Active) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 117.0 ± 1.2 MiB | 143.8 ± 0.5 MiB | 147.9 ± 1.2 MiB | 142.7 ± 1.1 MiB | **40.1 ± 0.0 MiB** | 21→24 / 26→29 |
| **EasyWolf Hardware (WGPU)** | 234.2 ± 4.6 MiB | 301.2 ± 4.4 MiB | 308.0 ± 4.3 MiB | 471.5 ± 1.4 MiB | 178.9 ± 0.6 MiB | 17→17 / 27→27 |
| **EasyWolf Software (`--renderer software`)** | **104.0 ± 0.1 MiB** | **109.2 ± 0.2 MiB** | **112.1 ± 0.5 MiB** | **80.0 ± 0.4 MiB** | — *(CPU only)* | **16→16 / 20→20** |

  </div>
</div>

> [!NOTE]
> **Working Set vs. Private Commit in Hardware WGPU Mode:**
> - **Fixed GPU Driver Overhead:** On discrete GPUs, WGPU initializes Vulkan/DX12 swapchain targets, descriptor heaps, staging buffers, and driver shader caches, adding ~180–200 MiB of resident Working Set, ~178–202 MiB of dedicated VRAM, and `471.5–618.6 MiB` of Private Commit (including 36% higher Private Commit than `Game.exe` on Rewot.16: `618.6` vs `454.8 MiB`).
> - **Scaling Under Load:** On lightweight titles (`Official Sample`, `Mad Father`), that fixed driver baseline puts Hardware Working Set above `Game.exe`, while `--renderer software` stays 24–26% below `Game.exe`'s peak Working Set and 34–44% below its Private Commit. On heavyweight `Rewot.16` (591 image assets), `Game.exe` climbs to `470.5 MiB` peak Working Set, while EasyWolf stays lower in both Hardware (`437.8 MiB`, -7% Peak WS) and Software (`288.8 MiB`, -39% Peak WS, -48% Private Commit) modes.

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
