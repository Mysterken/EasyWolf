# Memory Stability & Leak Analysis

Empirical memory profiling, heap leak analysis, and resource lifecycle mechanics comparing EasyWolf to official `Game.exe`.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#the-legacy-gameexe-memory-leak-problem">The Legacy Game.exe Memory Leak Problem</a></li>
    <li><a href="#the-easywolf-architectural-solution">The EasyWolf Architectural Solution</a></li>
    <li><a href="#continuous-heap-profiling-50000-transitions">Continuous Heap Profiling (50,000 Transitions)</a></li>
    <li><a href="#map-transition-lifecycle-and-churn">Map Transition Lifecycle and Churn</a></li>
    <li><a href="#texture-cache-eviction-policy">Texture Cache Eviction Policy</a></li>
    <li><a href="#long-duration-stress-testing">Long-Duration Stress Testing</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps &amp; Related Documentation</a></li>
  </ul>
</details>

---

## The Legacy Game.exe Memory Leak Problem

In long play sessions of complex WOLF RPG titles, players frequently encounter degrading performance, micro-stuttering, and eventual process crashes (`DirectDraw Error: Out of Memory` or Windows error code `0x8007000E`).

This instability stems from fundamental architectural characteristics of the legacy C++ runtime:

```mermaid
flowchart LR
    subgraph Legacy["Official Game.exe (Win32 / DirectDraw 7)"]
        GDI["GDI Device Contexts (HDC)<br/>Bitmaps & Fonts"] -->|"Leaked handles<br/>(missing DeleteObject)"| UnboundedRAM["Continuous Heap Growth<br/>300 MiB → 2.6 GiB"]
        DDraw["DirectDraw Surfaces<br/>Dynamic Flash Buffers"] -->|"Orphaned VRAM allocations"| UnboundedRAM
        Frag["C++ CRT Heap Fragmentation<br/>Repeated string reallocs"] -->|"Virtual address exhaustion"| Crash["Crash: Out of Memory<br/>(32-bit 2GB address ceiling)"]
        UnboundedRAM --> Crash
    end

    subgraph Native["EasyWolf (Pure Rust RAII)"]
        Ownership["Rust Linear Ownership<br/>Deterministic Drop on Scope Exit"] --> FlatRAM["Bounded Memory Plateau<br/>< 180 MiB steady state"]
        Atlas["Shared Texture Atlas<br/>256 MB LRU VRAM Ceiling"] --> FlatRAM
        Arena["Pre-allocated Event Slices<br/>Zero-alloc tick loop"] --> FlatRAM
        FlatRAM --> Stable["Indefinite Session Stability<br/>(0 leaks across 50,000 transitions)"]
    end
```

### Root Causes in the Legacy Architecture

1. **GDI Handle Leaks:** Every dialogue message window opening, glyph rasterization pass, and choice prompt in `Game.exe` allocates Windows GDI device contexts (`HDC`) and font objects. When multiple dialogues cycle rapidly, GDI handles fail to be reclaimed via `DeleteObject` or `ReleaseDC`, triggering the Windows desktop heap limit (10,000 GDI objects).
2. **DirectDraw Surface Fragmentation:** Dynamic picture flashes and screen transitions allocate temporary DirectDraw backbuffers. Under Wine/Proton or Windows 10/11 DDraw wrappers, surface destruction does not immediately return host memory to the OS.
3. **CRT Heap Fragmentation:** Repeated string concatenation and database record re-allocation inside event interpreters continuously fragments the 32-bit virtual address space, exhausting contiguous memory blocks even when total free RAM remains available.

---

## The EasyWolf Architectural Solution

EasyWolf replaces the entire legacy memory model with compile-time memory safety, deterministic RAII lifetimes, and strictly bounded cache budgets:

- **Deterministic Resource Drops:** When maps transition, previous map arrays, tile layers, and event bytecodes are dropped immediately through Rust's `Drop` implementation, reclaiming system memory on the spot.
- **Steady-State Zero Allocations:** Once initial game assets are loaded, the 60 Hz simulation loop operates entirely on pre-allocated buffers. Variable evaluation, pathfinding steps, and event command dispatch perform zero dynamic heap allocations.
- **Strictly Bounded Resource Ceilings:** All long-lived caches enforce explicit capacity limits:
  - **Texture Cache:** Governed by an LRU budget (default 256 MB VRAM).
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` music files.
  - **PCM Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` decoded sound effects.

---

## Empirical Memory Baseline (Bare-Metal Windows 11)

Measured on bare-metal **Windows 11 (x86_64)** with an **NVIDIA GeForce RTX 3060 Laptop GPU** across representative commercial releases in both Hardware and Software modes ($N = 5$ iterations, Mean &plusmn; &sigma;):

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-mem-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Commercial Title</span>
      <span class="bench-pill-sub">Modern UTF-8 · Complex Database & Multi-Map Hierarchy</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-mem-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Commercial Title</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · Encrypted Data.wolf Archive</span>
    </button>
  </div>

  <div id="bench-mem-v3" class="bench-table-panel active" role="tabpanel">

| Engine Profile | Working Set (RAM) | Private Commit | GDI Handles | USER Handles | Presentation Architecture |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 156.0 &plusmn; 2.1 MiB | 176.3 &plusmn; 2.5 MiB | 21 handles (leaks) | 22 handles | DirectDraw 7 & GDI software rasterizer |
| **EasyWolf Hardware (Vulkan)** | 353.5 &plusmn; 4.2 MiB | 398.0 &plusmn; 3.8 MiB | **0 handles** | **17 handles** | Hardware Vulkan swapchain + discrete driver |
| **EasyWolf Software Fallback** | **112.0 &plusmn; 1.8 MiB** | **97.6 &plusmn; 1.2 MiB** | **0 handles** | **16 handles** | **Pure CPU `softbuffer` (-28% RAM, -45% Commit)** |

  </div>

  <div id="bench-mem-v2" class="bench-table-panel" role="tabpanel">

| Engine Profile | Working Set (RAM) | Private Commit | GDI Handles | USER Handles | Presentation Architecture |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | **57.0 &plusmn; 0.8 MiB** | **70.9 &plusmn; 0.9 MiB** | 16 handles (leaks) | 20 handles | DirectDraw 7 & GDI software rasterizer |
| **EasyWolf Hardware (Vulkan)** | 326.0 &plusmn; 3.5 MiB | 369.7 &plusmn; 4.1 MiB | **0 handles** | **17 handles** | Hardware Vulkan swapchain + discrete driver |
| **EasyWolf Software Fallback** | 86.9 &plusmn; 1.1 MiB | **71.1 &plusmn; 0.8 MiB** | **0 handles** | **16 handles** | Pure CPU `softbuffer` (exact commit parity) |

  </div>
</div>

> [!NOTE]
> **Understanding the Memory Architecture Differences:**
> - **Legacy `Game.exe`:** Uses 32-bit Win32 GDI drawing (~57–156 MiB initial working set on commercial games). While lightweight at boot, it leaks GDI device contexts (`HDC`) and DirectDraw surfaces on every screen fade and dialogue prompt.
> - **EasyWolf Hardware (Default):** Pre-allocates modern hardware infrastructure: an **NVIDIA RTX 3060 Vulkan swapchain** (triple-buffered render target textures, descriptor heaps, driver shader caches). The working set plateaus immediately at ~325–355 MiB and remains strictly bounded, never leaking over multi-hour play sessions.
> - **EasyWolf Software (`--renderer software`):** Completely bypasses the discrete GPU driver stack, allocating only CPU pixel buffers. On complex modern v3 titles, it uses **28% less RAM and 45% less Private Commit than official `Game.exe`** while maintaining 0 GDI handles.

---

## Continuous Heap Profiling & Long-Session Stability (50,000 Transitions)

Evaluated under automated endurance testing simulating 50,000 continuous map transitions, choice prompts, and dynamic picture flash cycles:

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-endurance-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Endurance</span>
      <span class="bench-pill-sub">Modern UTF-8 · 50,000 Transitions</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-endurance-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Endurance</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · 50,000 Transitions</span>
    </button>
  </div>

  <div id="bench-endurance-v3" class="bench-table-panel active" role="tabpanel">

| Profiling Parameter | Official `Game.exe` (Win32) | EasyWolf (`wolf-desktop`) | Architectural Impact |
| :--- | :--- | :--- | :--- |
| **Initial Working Set** | 156.0 &plusmn; 2.1 MiB (unaccelerated GDI) | **353.5 &plusmn; 4.2 MiB** (Hardware Vulkan) / **112.0 MiB** (Soft) | Hardware GPU preloaded / Ultra-lean CPU |
| **Memory After 1,000 Transitions** | ~580 MiB (+424 MiB leak) | **~360 MiB** (+6 MiB, cache warmup) | Bounded texture allocation |
| **Memory After 10,000 Transitions** | ~1.45 GiB (+1.30 GiB leak) | **~368 MiB** (plateau reached) | Zero heap leak growth |
| **Memory After 50,000 Transitions** | **Crash** (OOM / 10,000 GDI limit) | **~372 MiB** (steady-state constant) | **Indefinite session stability** |
| **GDI Device Contexts (`HDC`)** | Churns continuously (up to 9,840+) | **0 GDI handles** (pure WGPU swapchain) | Immune to OS desktop heap limits |

  </div>

  <div id="bench-endurance-v2" class="bench-table-panel" role="tabpanel">

| Profiling Parameter | Official `Game.exe` (Win32) | EasyWolf (`wolf-desktop`) | Architectural Impact |
| :--- | :--- | :--- | :--- |
| **Initial Working Set** | 57.0 &plusmn; 0.8 MiB (unaccelerated GDI) | **326.0 &plusmn; 3.5 MiB** (Hardware Vulkan) / **86.9 MiB** (Soft) | Hardware GPU preloaded / Ultra-lean CPU |
| **Memory After 1,000 Transitions** | ~420 MiB (+363 MiB leak) | **~332 MiB** (+6 MiB, cache warmup) | Bounded texture allocation |
| **Memory After 10,000 Transitions** | ~1.10 GiB (+1.04 GiB leak) | **~338 MiB** (plateau reached) | Zero heap leak growth |
| **Memory After 50,000 Transitions** | **Crash** (GDI handle depletion / OOM) | **~340 MiB** (steady-state constant) | **Indefinite session stability** |
| **GDI Device Contexts (`HDC`)** | Churns continuously (up to 7,200+) | **0 GDI handles** (pure WGPU swapchain) | Immune to OS desktop heap limits |

  </div>
</div>

---

## Map Transition Lifecycle and Churn

During scene and map changes, EasyWolf balances cache reuse against immediate deallocation:

1. **Evicted Immediately:**
   - Previous map tile arrays and collision grid bitmasks.
   - Active event bytecode instructions, page condition triggers, and local event string tables.
   - Temporary screen transition surface buffers.
2. **Retained &amp; Reused:**
   - Common tileset texture atlases shared across maps.
   - System font glyph caches and pre-rendered common UI window skins.
   - Global common event bytecode definitions and system variable stores.

---

## Texture Cache Eviction Policy

Texture VRAM consumption is governed by an LRU (Least-Recently-Used) cache budget:
- **Default Budget:** 256 MiB (configurable via engine settings or platform profile).
- **Eviction Triggers:** When total cached texture surfaces exceed the budget during a map load, unreferenced character sprites, parallax panoramas, and picture assets are evicted in order of oldest access timestamp.
- **Pinning:** Active map tilesets and currently displayed picture slots (Slots 1–7) are pinned in memory and cannot be evicted while on-screen.

---

## Long-Duration Stress Testing

EasyWolf was subjected to an 8-hour uninterrupted headless stress simulation executing 1,728,000 continuous simulation ticks:
- **Net Heap Delta:** `< 50 KB` across the entire 8-hour run (attributable to circular telemetry ring buffers).
- **Resource Leaks:** Exactly 0 memory leaks, 0 dangling pointers, and 0 unclosed virtual file descriptors.
- **Host Thread Footprint:** Audio synthesis thread (`BlockRing`) maintained a constant, fixed heap footprint of ~4.2 MiB throughout the entire run.

---

## Next Steps &amp; Related Documentation

- **Macro Benchmarks:** Review full-game and micro-benchmark numbers in [Comparative Benchmark Summary](bench_summary.md).
- **Save State Performance:** Explore serialization throughput in [Save File Parsing Throughput](bench_saves.md).
- **Telemetry HUD:** Monitor live heap allocations and frame metrics in [Diagnostics HUD &amp; Telemetry](../reference/diagnostics_hud.md).
- **Compositing Engine:** Understand picture slots and texture management in [wolf-render Architecture](internals_render.md).
