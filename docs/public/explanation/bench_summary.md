# Comparative Benchmark Summary

Detailed bare-metal Windows 11 measurements comparing official WOLF RPG Editor `Game.exe` (32-bit Win32) against native 64-bit EasyWolf (`wolf-desktop.exe`) in Hardware WGPU and Software (`--renderer software`) modes across three publicly available freeware titles.

---

## Test Environment and Methodology

All Windows measurements were executed natively on bare-metal hardware without Wine or emulation:

- **Host Machine:** AMD Ryzen 7 4800H (16 logical threads), AMD Radeon Graphics (driver `30.0.13036.2`, active 240 Hz display) + NVIDIA GeForce RTX 3060 Laptop GPU (driver `32.0.15.8157`), Windows 11 Pro (Build 26300).

- **Build Under Test:** EasyWolf commit `303ec564ac50`, `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `91e280a92cfa3aa8`). EasyWolf runs with its default timer-driven 60 Hz pacing (`--tick-source timer`, `--spin-ms 0`) and low-power DirectX 12 GPU selection (`--gpu-power low`, `MemoryHints::MemoryUsage`).

- **Tested Runtimes:**
  - **Official `Game.exe`:** Shipped 32-bit Win32 PE executable running under standard WoW64 (DirectX 9 / DxLib multimedia library + Win32 GDI).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit binary using WGPU hardware presentation (DirectX 12 on the integrated AMD Radeon GPU under default `--gpu-power low`; pass `--gpu-power high` to request the discrete GPU).
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit binary using the CPU `softbuffer` presenter.

- **Staging & Scripted Input Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files into local Windows NTFS storage with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini` (leaving original folders untouched), then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine:
  1. **Cold Startup (TTI):** Wall-clock time from `Process.Start` until the first visible window (≥ 160 × 120 px). Both the 5-run median and full Mean ± σ are stored in [`benchmark_results.json`](../data/benchmark_results.json); iteration 0 on a freshly staged path can include a one-time Windows Defender scan.
  2. **Idle Phase (3.0 s):** After a 2.5 s settle window (and waiting past `Game.exe` startup banners), the runner samples `TotalProcessorTime` CPU% (`100%` = one logical core), Working Set (resident RAM), Private Commit (committed private virtual memory), `GetGuiResources` GDI/USER handles, and Windows Performance Data Helper (PDH) GPU/VRAM counters.
  3. **Active Gameplay Phase (8.0 s):** The runner focuses the game window (verified 5/5 iterations on every engine), executes a Continue/slot-select prelude into a saved gameplay scene, and replays 8.0 s of scripted gameplay input via Win32 `SendInput` (derived from recorded `.ewbug.zip` gameplay recordings) while sampling CPU%, working set, peak working set, handles, and GPU/VRAM.
  4. **Pacing Telemetry (`wolf-desktop.exe`):** Graceful `CloseMainWindow()` flushes `--pacing-log` per-frame CSVs (skipping the first 60 warm-up frames per run), pooling ~3,939–4,959 frames across the 5 iterations to compute real frame interval, jitter (`|interval - median|`), render, tick, and input-to-present (`winit` input event to next swapchain present) distributions. `Game.exe` is uninstrumented and is marked `—`.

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
| **Cold Startup (Median TTI)** | **110.8 ms** *(min 92.3)* | 295.2 ms *(min 249.9)* | 260.8 ms *(min 252.0)* |
| **Idle CPU (1 core = 100%)** | 81.4 ± 8.4% | **34.7 ± 1.4%** | 175.7 ± 16.4% |
| **Active Gameplay CPU** | 71.1 ± 3.1% | **43.8 ± 2.0%** | 190.8 ± 5.2% |
| **Idle Working Set / Private** | 452.6 / 460.9 MiB | 313.0 / 403.1 MiB | **183.6 / 163.8 MiB** |
| **Active Working Set / Private** | 483.5 / 515.9 MiB | 369.5 / 460.1 MiB | **187.4 / 167.9 MiB** |
| **Peak Working Set** | 484.7 ± 16.9 MiB | 380.3 ± 6.7 MiB | **188.7 ± 0.2 MiB** |
| **Active VRAM / GPU Utilization** | **86.7 MiB** / 13.7% | 127.6 MiB / 25.0% | — *(CPU only)* |
| **Handles (Idle → Active)** | 22→27 GDI / 39→39 USER | **13→13 GDI / 17→17 USER** | 16→16 GDI / 18→18 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.66 ms *(3,939 frames)* | 16.65 ms *(4,959 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | **0.55 / 1.90 / 3.85 ms** | 0.76 / 2.83 / 4.13 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **2.05 / 4.41 ms** | 9.98 / 13.50 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.17 / 0.78 ms | 0.17 / **0.73 ms** |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **10.36 / 17.17 / 19.00 ms** | 16.20 / 31.18 / 33.95 ms |

  </div>

  <div id="bench-detail-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **153.7 ms** *(min 142.4)* | 235.5 ms *(min 209.4)* | 220.6 ms *(min 189.7)* |
| **Idle CPU (1 core = 100%)** | 45.9 ± 9.0% | **16.4 ± 0.9%** | 17.9 ± 3.0% |
| **Active Gameplay CPU** | 46.3 ± 0.8% | **16.5 ± 0.7%** | 17.9 ± 1.2% |
| **Idle Working Set / Private** | 113.6 / 105.7 MiB | 163.8 / 238.9 MiB | **60.4 / 40.7 MiB** |
| **Active Working Set / Private** | 112.3 / 110.7 MiB | 159.3 / 234.3 MiB | **61.0 / 41.2 MiB** |
| **Peak Working Set** | 132.0 ± 2.2 MiB | 166.3 ± 1.7 MiB | **63.7 ± 0.2 MiB** |
| **Active VRAM / GPU Utilization** | **29.5 MiB** / 4.7% | 111.2 MiB / 12.1% | — *(CPU only)* |
| **Handles (Idle → Active)** | 18→18 GDI / 20→20 USER | **13→13 GDI / 17→17 USER** | 16→16 GDI / 18→18 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.66 ms *(4,910 frames)* | 16.67 ms *(4,698 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.43 / 1.49 / 2.32 ms | **0.43 / 1.48 / 2.27 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 1.07 / **1.96 ms** | **1.03** / 2.10 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.20 / **0.66 ms** | 0.20 / 0.70 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **9.26 / 16.20** / 19.03 ms | 10.08 / 17.36 / **18.88 ms** |

  </div>

  <div id="bench-detail-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **95.7 ms** *(min 81.1)* | 179.3 ms *(min 155.0)* | 156.7 ms *(min 145.8)* |
| **Idle CPU (1 core = 100%)** | 33.9 ± 2.4% | **13.2 ± 1.4%** | 26.7 ± 1.8% |
| **Active Gameplay CPU** | 41.0 ± 1.7% | **19.2 ± 1.1%** | 26.9 ± 1.1% |
| **Idle Working Set / Private** | 111.8 / 107.3 MiB | 166.3 / 224.4 MiB | **61.1 / 39.5 MiB** |
| **Active Working Set / Private** | 142.4 / 124.4 MiB | 180.5 / 272.6 MiB | **64.0 / 42.0 MiB** |
| **Peak Working Set** | 142.8 ± 16.4 MiB | 182.9 ± 1.0 MiB | **65.6 ± 0.3 MiB** |
| **Active VRAM / GPU Utilization** | **35.1 MiB** / 5.0% | 127.3 MiB / 9.8% | — *(CPU only)* |
| **Handles (Idle → Active)** | 21→24 GDI / 39→40 USER | **13→13 GDI / 17→17 USER** | 16→16 GDI / 18→18 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.68 ms *(4,748 frames)* | 16.66 ms *(4,570 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.47 / 1.61 / 5.14 ms | **0.46 / 1.50 / 2.73 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.08 / 3.85 ms** | 2.35 / 5.81 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | **0.10 / 0.77 ms** | 0.14 / 0.91 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **10.95 / 15.81 / 17.16 ms** | 12.13 / 17.67 / 19.29 ms |

  </div>
</div>

## Interpreting the Trade-Offs

- **CPU Usage Across Workloads:** EasyWolf Hardware keeps simulation ticks at `0.10–0.20 ms` median (`≤ 0.78 ms` P99) and uses less CPU than `Game.exe` on all three titles during both idle and active gameplay: **-57% idle / -38% active** on Rewot.16 (`34.7%` / `43.8%` vs `81.4%` / `71.1%`), **-64% idle / -64% active** on Mad Father Freeware (`16.4%` / `16.5%` vs `45.9%` / `46.3%`), and **-61% idle / -53% active** on Official Sample (`13.2%` / `19.2%` vs `33.9%` / `41.0%`). Even `--renderer software` undercuts `Game.exe` CPU on Mad Father (`17.9%` vs `46.3%`) and Official Sample (`26.9%` vs `41.0%`).

- **Integrated vs. Discrete GPU Default (`--gpu-power`):** On Windows, EasyWolf Hardware selects DirectX 12 first with `--gpu-power low` and `MemoryHints::MemoryUsage`, running on the integrated AMD Radeon GPU rather than waking the discrete RTX 3060. That holds OS handles flat at `13 GDI / 17 USER` across every title (about half `Game.exe`'s handle counts) and keeps dedicated VRAM at `111.2–127.6 MiB`, while trading higher integrated GPU utilization (`9.8–25.0%` vs `4.7–13.7%` on `Game.exe`) and shared system-RAM backing on unified-memory GPUs. Pass `--gpu-power high` to target a discrete GPU instead.

- **Software Renderer Trade-Off:** `--renderer software` cuts peak working set by **52% to 61%** (`63.7–188.7 MiB` vs `132.0–484.7 MiB`) and active private commit by **63% to 67%** relative to `Game.exe` across all three titles while eliminating GPU and VRAM dependencies, at the cost of higher CPU usage on multi-layer H.264/picture-heavy scenes (`190.8%` active CPU on Rewot.16 vs `43.8%` in Hardware mode).

- **Static-Frame Skipping & Planar Video:** Planar YUV420 GPU video conversion avoids CPU YUV-to-RGBA expansion during Rewot.16's looping title movie (`34.7%` Hardware idle CPU vs `81.4%` on `Game.exe`), while static-frame change detection skips redundant GPU redraws and swapchain presents when scene state is unchanged.

- **Frame Pacing & Tail Latency:** EasyWolf holds a `16.65–16.68 ms` median frame interval across all three titles, with Hardware render P99 at `1.96–4.41 ms` (`0.10–0.20 ms` median ticks), present jitter P99 at `2.32–5.14 ms`, and P99 input-to-present latency at `17.16–19.03 ms` across all three titles (`9.26–10.95 ms` median). In default timer-driven mode, `FixedTimestep` caps catch-up ticks to 5 (`83.33 ms`) to prevent simulation runaway after stalls; `--tick-source vsync` is also available to lock ticks to integer sub-multiples of vblank on 120–240 Hz displays.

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
