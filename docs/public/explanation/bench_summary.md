# Comparative Benchmark Summary

Detailed bare-metal Windows 11 measurements comparing official WOLF RPG Editor `Game.exe` (32-bit Win32) against native 64-bit EasyWolf (`wolf-desktop.exe`) in Hardware WGPU and Software (`--renderer software`) modes across three publicly available freeware titles.

---

## Test Environment and Methodology

All Windows measurements were executed natively on bare-metal hardware without Wine or emulation:

- **Host Machine:** AMD Ryzen 7 4800H (16 logical threads), AMD Radeon Graphics (driver `30.0.13036.2`, active 240 Hz display) + NVIDIA GeForce RTX 3060 Laptop GPU (driver `32.0.15.8157`), Windows 11 Pro (Build 26300).

- **Build Under Test:** EasyWolf commit `a1f0f9584a1a`, `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `d3e693ed70b1cfb2`). Measured under that commit's default timer-driven 60 Hz pacing (`--tick-source timer`, `--spin-ms 0`) and low-power DirectX 12 GPU selection (`--gpu-power low`, `MemoryHints::MemoryUsage`); current builds default to `--tick-source auto` and `--frame-latency 1`.

- **Tested Runtimes:**
  - **Official `Game.exe`:** Shipped 32-bit Win32 PE executable running under standard WoW64 (DirectX 9 / DxLib multimedia library + Win32 GDI).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit binary using WGPU hardware presentation (DirectX 12 on the integrated AMD Radeon GPU under default `--gpu-power low`; pass `--gpu-power high` to request the discrete GPU).
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit binary using the CPU `softbuffer` presenter.

- **Staging & Scripted Input Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files into local Windows NTFS storage with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini` (leaving original folders untouched), then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine:
  1. **Cold Startup (TTI):** Wall-clock time from `Process.Start` until the first visible window (≥ 160 × 120 px). Both the 5-run median and full Mean ± σ are stored in [`benchmark_results.json`](../data/benchmark_results.json); iteration 0 on a freshly staged path can include a one-time Windows Defender scan.
  2. **Idle Phase (3.0 s):** After a 2.5 s settle window (and waiting past `Game.exe` startup banners), the runner samples `TotalProcessorTime` CPU% (`100%` = one logical core), Working Set (resident RAM), Private Commit (committed private virtual memory), `GetGuiResources` GDI/USER handles, and Windows Performance Data Helper (PDH) GPU/VRAM counters.
  3. **Active Gameplay Phase (8.0 s):** The runner focuses the game window (verified 5/5 iterations on every engine), executes a Continue/slot-select prelude into a saved gameplay scene, and replays 8.0 s of scripted gameplay input via Win32 `SendInput` (derived from recorded `.ewbug.zip` gameplay recordings) while sampling CPU%, working set, peak working set, handles, and GPU/VRAM.
  4. **Pacing Telemetry (`wolf-desktop.exe`):** Graceful `CloseMainWindow()` flushes `--pacing-log` per-frame CSVs (skipping the first 60 warm-up frames per run), pooling `1,389–5,060` presented frames across the 5 iterations (hardware mode skips redundant presents on unchanged static frames) to compute real frame interval, jitter (`|interval - median|`), render, tick, and input-to-present (`winit` input event to next swapchain present) distributions. `Game.exe` is uninstrumented and is marked `—`.

## Per-Game Bare-Metal Windows Measurements

Values below show **Mean ± σ** across `N = 5` iterations unless labeled as **Median** or **P50 / P99**.

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-detail-rewot" role="tab" aria-selected="true">
      <span class="bench-pill-title">Rewot.16 (v3.634)</span>
      <span class="bench-pill-sub">Heavyweight RPG · 591 Image Assets</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-detail-madfather" role="tab" aria-selected="false">
      <span class="bench-pill-title">Mad Father Freeware (v2.x)</span>
      <span class="bench-pill-sub">Encrypted Data.wolf · 340 Image Assets</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-detail-sample" role="tab" aria-selected="false">
      <span class="bench-pill-title">Official Sample (v3.691)</span>
      <span class="bench-pill-sub">Lightweight Baseline · 83 Image Assets</span>
    </button>
  </div>

  <div id="bench-detail-rewot" class="bench-table-panel active" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **93.6 ms** *(min 91.3)* | 234.6 ms *(min 220.3)* | 251.3 ms *(min 220.5)* |
| **Idle CPU (1 core = 100%)** | 63.5 ± 10.3% | **33.5 ± 2.6%** | 176.6 ± 10.5% |
| **Active Gameplay CPU** | 37.6 ± 1.8% | **13.2 ± 1.5%** | 29.8 ± 1.7% |
| **Idle Working Set / Private** | 451.4 / 459.6 MiB | 312.5 / 403.4 MiB | **184.2 / 164.3 MiB** |
| **Active Working Set / Private** | 393.3 / 414.8 MiB | 372.0 / 489.6 MiB | **174.7 / 168.5 MiB** |
| **Peak Working Set** | 482.9 ± 16.3 MiB | 397.7 ± 5.1 MiB | **194.9 ± 0.3 MiB** |
| **Active VRAM / GPU Utilization** | **117.0 MiB** / 5.8% | 127.6 MiB / **3.8%** | — *(CPU only)* |
| **Handles (Idle → Active)** | 22→22 GDI / 39→39 USER | **13→13 GDI / 17→17 USER** | 16→16 GDI / 18→18 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.66 ms *(1,389 frames)* | 16.65 ms *(4,801 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | **0.46** / 5.11 / 14.94 ms | 0.55 / **2.17 / 6.25 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.18 / 3.38 ms** | 2.25 / 12.63 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | **0.16** / 6.42 ms | 0.17 / **3.01 ms** |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **9.95 / 16.74 / 30.93 ms** | 12.13 / 28.82 / 31.58 ms |

  </div>

  <div id="bench-detail-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **147.6 ms** *(min 140.3)* | 190.3 ms *(min 172.7)* | 188.6 ms *(min 175.6)* |
| **Idle CPU (1 core = 100%)** | 48.0 ± 5.8% | **15.0 ± 0.7%** | 17.8 ± 2.5% |
| **Active Gameplay CPU** | 46.2 ± 3.5% | **13.3 ± 2.1%** | 38.4 ± 1.3% |
| **Idle Working Set / Private** | 113.4 / 106.2 MiB | 164.3 / 239.9 MiB | **60.3 / 40.6 MiB** |
| **Active Working Set / Private** | 136.2 / 142.0 MiB | 207.1 / 314.2 MiB | **71.7 / 53.7 MiB** |
| **Peak Working Set** | 166.3 ± 2.2 MiB | 212.7 ± 0.4 MiB | **74.7 ± 1.4 MiB** |
| **Active VRAM / GPU Utilization** | **51.5 MiB** / 4.5% | 143.3 MiB / **1.7%** | — *(CPU only)* |
| **Handles (Idle → Active)** | 18→17 GDI / 19→19 USER | **13→13 GDI / 17→17 USER** | 16→16 GDI / 18→18 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.67 ms *(3,091 frames)* | 16.65 ms *(4,800 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | **0.39 / 1.43** / 9.39 ms | 0.43 / 1.47 / **7.07 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.14 / 2.30 ms** | 4.27 / 6.18 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | **0.20** / 2.20 ms | 0.21 / **1.24 ms** |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **10.79 / 16.98** / 23.91 ms | 12.51 / 17.15 / **20.73 ms** |

  </div>

  <div id="bench-detail-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **76.4 ms** *(min 56.9)* | 155.4 ms *(min 137.5)* | 147.2 ms *(min 125.9)* |
| **Idle CPU (1 core = 100%)** | 32.3 ± 2.6% | **14.0 ± 2.0%** | 27.4 ± 1.1% |
| **Active Gameplay CPU** | 38.8 ± 0.8% | **17.8 ± 2.5%** | 27.6 ± 1.2% |
| **Idle Working Set / Private** | 112.0 / 107.3 MiB | 167.4 / 226.5 MiB | **60.8 / 39.0 MiB** |
| **Active Working Set / Private** | 142.8 / 124.7 MiB | 182.7 / 277.3 MiB | **64.2 / 42.3 MiB** |
| **Peak Working Set** | 143.2 ± 16.5 MiB | 185.2 ± 2.8 MiB | **65.8 ± 0.7 MiB** |
| **Active VRAM / GPU Utilization** | **35.1 MiB** / **4.9%** | 127.3 MiB / 11.2% | — *(CPU only)* |
| **Handles (Idle → Active)** | 21→24 GDI / 39→40 USER | **13→13 GDI / 17→17 USER** | 16→16 GDI / 18→18 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.66 ms *(5,060 frames)* | 16.66 ms *(4,804 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | **0.34 / 1.18** / 3.85 ms | 0.45 / 1.36 / **2.19 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.05 / 3.53 ms** | 2.53 / 6.13 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | **0.12 / 0.79 ms** | 0.13 / 0.80 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **9.47 / 16.43 / 17.57 ms** | 10.26 / 16.94 / 18.30 ms |

  </div>
</div>

## Interpreting the Trade-Offs

- **CPU Usage Across Workloads:** Both EasyWolf renderers now use less CPU than `Game.exe` on all three titles during idle and active gameplay: Hardware trims active CPU by **65%** on Rewot.16 (`13.2%` vs `37.6%`), **71%** on Mad Father Freeware (`13.3%` vs `46.2%`), and **54%** on Official Sample (`17.8%` vs `38.8%`). Even `--renderer software` undercuts `Game.exe` active CPU on all three titles (`29.8%` vs `37.6%` on Rewot.16, `38.4%` vs `46.2%` on Mad Father, and `27.6%` vs `38.8%` on Official Sample).

- **Integrated vs. Discrete GPU Default (`--gpu-power`):** On Windows, EasyWolf Hardware selects DirectX 12 first with `--gpu-power low` and `MemoryHints::MemoryUsage`, running on the integrated AMD Radeon GPU rather than waking the discrete RTX 3060. That holds OS handles flat at `13 GDI / 17 USER` across every title (up to 58% fewer handles than `Game.exe`), lowers GPU utilization below `Game.exe` during dialogue and hallway exploration (`3.8%` vs `5.8%` on Rewot.16; `1.7%` vs `4.5%` on Mad Father thanks to static-frame present skipping), and uses `127.3–143.3 MiB` of dedicated VRAM plus DX12 shared system-RAM backing. Pass `--gpu-power high` to target a discrete GPU instead.

- **Software Renderer Trade-Off:** `--renderer software` cuts peak working set by **54% to 60%** (`65.8–194.9 MiB` vs `143.2–482.9 MiB`) and active private commit by **59% to 66%** relative to `Game.exe` across all three titles while eliminating GPU and VRAM dependencies, at the cost of higher CPU usage during Rewot.16's looping title movie (`176.6%` idle CPU vs `63.5%` on `Game.exe`).

- **Static-Frame Skipping & Planar Video:** Planar YUV420 GPU video conversion avoids CPU YUV-to-RGBA expansion during Rewot.16's looping title movie (`33.5%` Hardware idle CPU vs `63.5%` on `Game.exe`), while static-frame change detection skips redundant GPU redraws and swapchain presents between dialogue waits (`1,389` HW presents vs `4,801` SW presents on Rewot.16, and `3,091` HW presents vs `4,800` SW presents on Mad Father).

- **Frame Pacing & Tail Latency:** EasyWolf holds a `16.65–16.67 ms` median frame interval across all three titles, with Hardware render medians at `1.05–1.18 ms` (`2.30–3.53 ms` P99), simulation ticks at `0.12–0.20 ms` median, present jitter P50 at `0.34–0.46 ms`, and median input-to-present latency at `9.47–10.79 ms` (`17.57–30.93 ms` P99). Under the benchmarked timer-driven mode, `FixedTimestep` caps catch-up ticks to 5 (`83.33 ms`) to prevent simulation runaway after stalls; `--tick-source auto` (now default) and `--tick-source vsync` can also lock ticks to integer sub-multiples of vblank on 120–240 Hz displays.

## Architectural Stack Comparison

```mermaid
flowchart TD
    subgraph Native["EasyWolf Native Windows Architecture (x86_64)"]
        E1["EasyWolf Runtime (Safe Rust)"] -->|"Platform Abstraction"| E2["wolf-render & wolf-host"]
        E2 -->|"WGPU / Softbuffer"| E3["Hardware GPU or CPU Swapchain"]
        E2 -->|"CPAL / WASAPI"| E4["Native Audio Output Stream"]
    end

    subgraph Legacy["Official Game.exe (Win32 WoW64 Subsystem)"]
        W1["Game.exe (32-bit x86 PE)"] -->|"Win32 / DirectX"| W2["DirectX 9 / DxLib & GDI"]
        W2 -->|"Legacy Blit"| W3["Window Surface Presentation"]
        W2 -->|"DirectSound"| W4["Legacy Audio Output"]
    end
```

---

## Next Steps

- **Memory Architecture:** Read [Memory Architecture & Cache Budgets](bench_memory.md).

- **Save Pipeline:** Read [Save State Pipeline](bench_saves.md).

- **Diagnostics:** Inspect live in-game metrics using the [Diagnostics HUD & Telemetry](../reference/diagnostics_hud.md).
