# Comparative Benchmark Summary

Detailed bare-metal Windows 11 measurements comparing official WOLF RPG Editor `Game.exe` (32-bit Win32) against native 64-bit EasyWolf (`wolf-desktop.exe`) in Hardware WGPU and Software (`--renderer software`) modes across three publicly available freeware titles.

---

## Test Environment and Methodology

All Windows measurements were executed natively on bare-metal hardware without Wine or emulation:

- **Host Machine:** AMD Ryzen 7 4800H (16 logical threads), NVIDIA GeForce RTX 3060 Laptop GPU (driver `32.0.15.8157`, 239 Hz) + AMD Radeon Graphics (driver `30.0.13036.2`, 240 Hz), Windows 11 Pro (Build 26300).

- **Build Under Test:** EasyWolf commit `ee08394876c5`, `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `7f1ff2e4e16c4b65`). EasyWolf runs with its default timer-driven 60 Hz pacing (`--tick-source timer`, `--spin-ms 0`).

- **Tested Runtimes:**
  - **Official `Game.exe`:** Shipped 32-bit Win32 PE executable running under standard WoW64 (DirectX 9 / DxLib multimedia library + Win32 GDI).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit binary using WGPU hardware presentation.
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit binary using the CPU `softbuffer` presenter.

- **Staging & Scripted Input Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files into local Windows NTFS storage with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini` (leaving original folders untouched), then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine:
  1. **Cold Startup (TTI):** Wall-clock time from `Process.Start` until the first visible window (≥ 160 × 120 px). Both the 5-run median and full Mean ± σ are stored in [`benchmark_results.json`](../data/benchmark_results.json); iteration 0 on a freshly staged path can include a one-time Windows Defender scan.
  2. **Idle Phase (3.0 s):** After a 2.5 s settle window (and waiting past `Game.exe` startup banners), the runner samples `TotalProcessorTime` CPU% (`100%` = one logical core), Working Set (resident RAM), Private Commit (committed private virtual memory), `GetGuiResources` GDI/USER handles, and Windows Performance Data Helper (PDH) GPU/VRAM counters.
  3. **Active Gameplay Phase (8.0 s):** The runner focuses the game window (verified 5/5 iterations on every engine) and drives Win32 `SendInput` (`Enter`, `Z`, `X`, and four-way arrow walks) to start gameplay, advance dialogue, walk maps, and toggle menus while sampling CPU%, working set, peak working set, handles, and GPU/VRAM.
  4. **Pacing Telemetry (`wolf-desktop.exe`):** Graceful `CloseMainWindow()` flushes `--pacing-log` per-frame CSVs (skipping the first 60 warm-up frames per run), pooling ~3,838–4,150 frames across the 5 iterations to compute real frame interval, jitter (`|interval - median|`), render, tick, and input-to-present (`winit` input event to next swapchain present) distributions. `Game.exe` is uninstrumented and is marked `—`.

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
| **Cold Startup (Median TTI)** | **160.7 ms** *(min 154.4)* | 391.7 ms *(min 344.2)* | 397.3 ms *(min 383.7)* |
| **Idle CPU (1 core = 100%)** | **64.4 ± 13.7%** | 116.3 ± 2.6% | 249.9 ± 17.2% |
| **Active Gameplay CPU** | 50.5 ± 3.7% | **39.2 ± 3.4%** | 159.8 ± 10.5% |
| **Idle Working Set / Private** | 454.2 / 481.4 MiB | 346.4 / 532.8 MiB | **224.2 / 196.2 MiB** |
| **Active Working Set / Private** | 419.7 / 454.8 MiB | 359.6 / 618.6 MiB | **230.8 / 237.7 MiB** |
| **Peak Working Set** | 470.5 ± 0.7 MiB | 437.8 ± 2.1 MiB | **288.8 ± 3.0 MiB** |
| **Active VRAM / GPU Utilization** | **76.0 MiB** / 1.3% | 202.1 MiB / 2.4% | — *(CPU only)* |
| **Handles (Idle → Active)** | 21→25 GDI / 26→27 USER | 17→17 GDI / 27→27 USER | **16→16 GDI / 20→20 USER** |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.66 ms *(4,091 frames)* | 16.63 ms *(3,838 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.39 / 2.56 / 12.46 ms | **0.64 / 3.28 / 6.83 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **0.76 / 5.09 ms** | 5.57 / 11.51 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.13 / 2.70 ms | 0.13 / 2.70 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **11.04 / 16.23 / 19.59 ms** | 14.64 / 20.30 / 30.93 ms |

  </div>

  <div id="bench-detail-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **194.7 ms** *(min 170.8)* | 376.8 ms *(min 348.2)* | 445.3 ms *(min 315.1)* |
| **Idle CPU (1 core = 100%)** | 42.2 ± 6.1% | **25.7 ± 5.5%** | 25.7 ± 4.0% |
| **Active Gameplay CPU** | 45.5 ± 7.5% | **25.9 ± 6.5%** | 63.1 ± 8.0% |
| **Idle Working Set / Private** | 102.8 / 105.7 MiB | 228.6 / 397.9 MiB | **100.7 / 72.1 MiB** |
| **Active Working Set / Private** | 128.4 / 129.6 MiB | 303.4 / 476.7 MiB | **113.4 / 85.9 MiB** |
| **Peak Working Set** | 160.3 ± 2.6 MiB | 311.2 ± 2.4 MiB | **119.2 ± 0.2 MiB** |
| **Active VRAM / GPU Utilization** | **48.6 MiB** / 1.4% | 178.6 MiB / 2.5% | — *(CPU only)* |
| **Handles (Idle → Active)** | 19→22 GDI / 20→20 USER | 17→17 GDI / 27→27 USER | **16→16 GDI / 20→20 USER** |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.67 ms *(4,084 frames)* | 16.67 ms *(3,876 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.36 / 2.02 / 8.51 ms | **0.53 / 2.48 / 6.84 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.19 / 3.22 ms** | 4.84 / 8.55 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.18 / 2.93 ms | 0.17 / 3.05 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **9.40 / 16.43 / 18.37 ms** | 13.94 / 18.78 / 24.81 ms |

  </div>

  <div id="bench-detail-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **142.1 ms** *(min 122.6)* | 361.8 ms *(min 346.6)* | 340.6 ms *(min 284.1)* |
| **Idle CPU (1 core = 100%)** | 35.7 ± 2.9% | **28.4 ± 3.3%** | 49.5 ± 5.1% |
| **Active Gameplay CPU** | 46.8 ± 1.4% | **32.8 ± 3.0%** | 41.1 ± 4.1% |
| **Idle Working Set / Private** | 117.0 / 126.9 MiB | 234.2 / 400.7 MiB | **104.0 / 74.2 MiB** |
| **Active Working Set / Private** | 143.8 / 142.7 MiB | 301.2 / 471.5 MiB | **109.2 / 80.0 MiB** |
| **Peak Working Set** | 147.9 ± 1.2 MiB | 308.0 ± 4.3 MiB | **112.1 ± 0.5 MiB** |
| **Active VRAM / GPU Utilization** | **40.1 MiB** / 1.3% | 178.9 MiB / 2.2% | — *(CPU only)* |
| **Handles (Idle → Active)** | 21→24 GDI / 26→29 USER | 17→17 GDI / 27→27 USER | **16→16 GDI / 20→20 USER** |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.67 ms *(4,150 frames)* | 16.67 ms *(3,865 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.36 / 1.74 / 6.66 ms | **0.35 / 1.32 / 2.74 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 2.37 / 14.11 ms | **1.56 / 4.35 ms** |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.12 / 0.68 ms | 0.12 / 0.96 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **10.20 / 16.80 / 34.09 ms** | 11.95 / 17.05 / 18.34 ms |

  </div>
</div>

## Interpreting the Trade-Offs

- **Active Gameplay CPU:** EasyWolf Hardware uses 22% to 43% less CPU than `Game.exe` during active gameplay across all three titles (`39.2%` vs `50.5%` on Rewot.16, `25.9%` vs `45.5%` on Mad Father, `32.8%` vs `46.8%` on Official Sample) while keeping simulation ticks at `0.12–0.18 ms` median.

- **Software Renderer Trade-Off:** `--renderer software` reduces peak working set by 24% to 39% relative to `Game.exe` and removes GPU/VRAM dependencies, at the cost of higher CPU usage on picture-heavy scenes (`159.8%` active CPU on Rewot.16 vs `39.2%` in Hardware mode). Software mode also logs ~210–285 fewer frames across 5 runs than Hardware mode because `softbuffer` skips presenting frames while PowerShell's PDH counter probe runs at the end of each phase.

- **Idle vs. Active CPU Differences:** On Rewot.16, the animated multi-picture title scene runs higher multi-thread CPU during the 3 s idle window (`116.3%` Hardware, `249.9%` Software) before dropping once scripted gameplay advances past the title (`39.2%` Hardware, `159.8%` Software). On Official Sample in Software mode, the title screen's continuous scrolling camera likewise uses slightly more CPU idle (`49.5%`) than during dialogue pauses in active play (`41.1%`).

- **Frame Pacing & Tail Latency:** EasyWolf holds a `16.63–16.67 ms` median frame interval across all three titles with median input-to-present latency of `9.40–11.04 ms` in Hardware mode (`11.95–14.64 ms` in Software mode). On Official Sample, Hardware mode shows higher P99 render (`14.11 ms`) and input-to-present (`34.09 ms`) tails than Software (`4.35 ms` / `18.34 ms`) due to occasional WGPU command-submission stalls during scene transitions; this tail is visible in the raw pacing telemetry and tracked for future optimization. In default timer-driven mode, `FixedTimestep` caps catch-up ticks to 5 (`83.33 ms`) to prevent simulation runaway after stalls; `--tick-source vsync` is also available to lock ticks to integer sub-multiples of vblank on 120–240 Hz displays.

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
