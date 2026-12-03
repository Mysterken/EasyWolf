# Comparative Benchmark Summary

Bare-metal Windows baseline metrics comparing official WOLF RPG Editor `Game.exe` against native EasyWolf (`wolf-desktop.exe`).

---

## Test Environment and Methodology

All measurements below were captured on bare-metal Windows hardware without virtualization or translation layers:
- **Reference Host:** AMD/Intel x86_64 / NVIDIA GeForce RTX 3060 Laptop GPU / Windows 11 64-bit.
- **Display Target:** 240.000 Hz (`\\.\DISPLAY4`, 16.67 ms target 60 UPS frame interval; High Performance Power Profile).
- **Tested Engines:**
  - **Official `Game.exe`:** 32-bit Win32 PE binary running through standard Windows on Windows (WoW64).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit MSVC binary (`x86_64-pc-windows-msvc`) on WGPU / Vulkan swapchain.
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit MSVC binary on CPU `softbuffer` rasterizer.
- **Game Baselines:**
  - **WOLF RPG v2.x Commercial Baseline:** Full commercial horror-adventure title (`Data.wolf` archive, Shift-JIS text, `.mps` maps, legacy audio).
  - **WOLF RPG v3.x Commercial Baseline:** Full commercial RPG title (uncompressed UTF-8 `Data/` tree, complex database structures, expanded picture engine).
- **Harness:** Automated Windows testing harness (`tools/benchmark_windows.py` and `tools/benchmark_runner.ps1`) driving native processes via monotonic stopwatches across $N = 5$ iterations per test suite.

> [!NOTE]
> **Idle vs. Active Gameplay Scope:** The Windows tables below measure **cold boot and idle title-screen baselines** (`tools/benchmark_runner.ps1` launches the process, samples startup, memory, handle counts, and pacing, then exits). Active in-game gameplay benchmarks (map traversal, dialogue/menu transitions, picture-heavy scenes, and live CPU/GPU frame timings) are scheduled to be captured and published before `v0.1.0`. For active headless frame-phase timings today, run `just bench`.

## Dual-Generation Idle Windows Baselines (Live Bare-Metal Execution)

Measured on bare-metal **Windows 11 (x86_64)** with an **NVIDIA GeForce RTX 3060 Laptop GPU** on a **240 Hz display** ($N = 5$ iterations, Mean &plusmn; &sigma;):

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-detail-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Commercial Title</span>
      <span class="bench-pill-sub">Modern UTF-8 · Complex Database &amp; Multi-Map Hierarchy</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-detail-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Commercial Title</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · Encrypted Data.wolf Archive</span>
    </button>
  </div>

  <div id="bench-detail-v3" class="bench-table-panel active" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware Vulkan) | EasyWolf (Software Fallback) | Empirical Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (TTI)** | **121.6 &plusmn; 13.2 ms** | 589.3 &plusmn; 11.5 ms | 608.8 &plusmn; 31.7 ms | `Game.exe` spawns a Win32 window faster; EasyWolf initializes full runtime in ~590 ms |
| **Idle Working Set (RAM)** | 156.0 &plusmn; 2.1 MiB (GDI Soft) | 353.5 &plusmn; 4.2 MiB (GPU Swapchain) | **112.0 &plusmn; 1.8 MiB** (CPU SIMD) | **-28% RAM in Software mode**; Hardware includes GPU driver + swapchain |
| **Private Commit** | 176.3 &plusmn; 2.5 MiB | 398.0 &plusmn; 3.8 MiB | **97.6 &plusmn; 1.2 MiB** | **-45% Private Commit in Software mode** |
| **GDI / USER Handles (Idle)** | 21 GDI handles | **17 USER handles** (0 GDI) | **16 USER handles** (0 GDI) | EasyWolf does not allocate Win32 GDI drawing objects |
| **Present P99 Jitter (240 Hz)** | 5.40 &plusmn; 0.65 ms | **0.89 &plusmn; 0.05 ms** | **1.14 &plusmn; 0.05 ms** | **6.1× smoother pacing**; decoupled fixed simulation loop |

  </div>

  <div id="bench-detail-v2" class="bench-table-panel" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware Vulkan) | EasyWolf (Software Fallback) | Empirical Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (TTI)** | **164.7 &plusmn; 8.8 ms** | 559.6 &plusmn; 43.2 ms | 532.8 &plusmn; 37.1 ms | `Game.exe` spawns a Win32 window faster; EasyWolf boots in ~530–560 ms |
| **Idle Working Set (RAM)** | **57.0 &plusmn; 0.8 MiB** (GDI Soft) | 326.0 &plusmn; 3.5 MiB (GPU Swapchain) | 86.9 &plusmn; 1.1 MiB (CPU SIMD) | Vulkan swapchain pre-allocated; Software mode reaches ~87 MiB |
| **Private Commit** | **70.9 &plusmn; 0.9 MiB** | 369.7 &plusmn; 4.1 MiB | **71.1 &plusmn; 0.8 MiB** | **Virtually identical commit in Software mode** |
| **GDI / USER Handles (Idle)** | 16 GDI handles | **17 USER handles** (0 GDI) | **16 USER handles** (0 GDI) | EasyWolf does not allocate Win32 GDI drawing objects |
| **Present P99 Jitter (240 Hz)** | 4.52 &plusmn; 0.33 ms | **0.84 &plusmn; 0.05 ms** | **1.14 &plusmn; 0.05 ms** | **5.4× smoother pacing** on 240 Hz display |

  </div>
</div>

## Frame-Time Jitter and Presentation

EasyWolf decouples simulation ($60\text{ UPS}$) from display presentation:
- In timer-driven mode, `FixedTimestep` caps catch-up ticks to 5 (83.33 ms), preventing simulation runaway after temporary stalls.
- On high-refresh displays (120 Hz, 144 Hz, 240 Hz), `VsyncSteps` locks ticks to integer sub-multiples of vblank without phase drift.

## Architectural Stack Comparison

```mermaid
flowchart TD
    subgraph Native["EasyWolf Native Windows Architecture (x86_64)"]
        E1["EasyWolf Runtime (Safe Rust)"] -->|"Platform Abstraction"| E2["wolf-render & wolf-host"]
        E2 -->|"WGPU / Softbuffer"| E3["Hardware GPU or CPU Swapchain"]
        E2 -->|"CPAL / WASAPI"| E4["Native Audio Output Stream"]
    end

    subgraph Legacy["Official Game.exe (Win32 WoW64 Subsystem)"]
        W1["Game.exe (32-bit x86 PE)"] -->|"Win32 / DirectX"| W2["DirectDraw / GDI Subsystem"]
        W2 -->|"Legacy Blit"| W3["Window Surface Presentation"]
        W2 -->|"DirectSound"| W4["Legacy Audio Output"]
    end
```

---

## Next Steps

- **Memory Architecture:** Read [Memory Architecture & Cache Budgets](bench_memory.md).
- **Save Pipeline:** Read [Save State Pipeline](bench_saves.md).
- **Diagnostics:** Inspect live in-game metrics using the [Diagnostics HUD & Telemetry](../reference/diagnostics_hud.md).
