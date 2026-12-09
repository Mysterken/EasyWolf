# Comparative Benchmark Summary

Detailed bare-metal Windows 11 measurements comparing official WOLF RPG Editor `Game.exe` (32-bit Win32) against native 64-bit EasyWolf (`wolf-desktop.exe`) in Hardware WGPU and Software (`--renderer software`) modes across three publicly available freeware titles.

---

## Test Environment and Methodology

All Windows measurements were executed natively on bare-metal hardware without Wine or emulation:

- **Host Machine:** AMD Ryzen 7 4800H (16 logical threads), AMD Radeon Graphics (driver `30.0.13036.2`, active 240 Hz display) + NVIDIA GeForce RTX 3060 Laptop GPU (driver `32.0.15.8157`), Windows 11 Pro (Build 26300).

- **Build Under Test:** EasyWolf commit `99005a06abc7`, `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `6362737402114499`). EasyWolf runs with its default timer-driven 60 Hz pacing (`--tick-source timer`, `--spin-ms 0`) and low-power DirectX 12 GPU selection (`--gpu-power low`, `MemoryHints::MemoryUsage`).

- **Tested Runtimes:**
  - **Official `Game.exe`:** Shipped 32-bit Win32 PE executable running under standard WoW64 (DirectX 9 / DxLib multimedia library + Win32 GDI).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit binary using WGPU hardware presentation (DirectX 12 on the integrated AMD Radeon GPU under default `--gpu-power low`; pass `--gpu-power high` to request the discrete GPU).
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit binary using the CPU `softbuffer` presenter.

- **Staging & Scripted Input Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files into local Windows NTFS storage with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini` (leaving original folders untouched), then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine:
  1. **Cold Startup (TTI):** Wall-clock time from `Process.Start` until the first visible window (≥ 160 × 120 px). Both the 5-run median and full Mean ± σ are stored in [`benchmark_results.json`](../data/benchmark_results.json); iteration 0 on a freshly staged path can include a one-time Windows Defender scan.
  2. **Idle Phase (3.0 s):** After a 2.5 s settle window (and waiting past `Game.exe` startup banners), the runner samples `TotalProcessorTime` CPU% (`100%` = one logical core), Working Set (resident RAM), Private Commit (committed private virtual memory), `GetGuiResources` GDI/USER handles, and Windows Performance Data Helper (PDH) GPU/VRAM counters.
  3. **Active Gameplay Phase (8.0 s):** The runner focuses the game window (verified 5/5 iterations on every engine) and drives Win32 `SendInput` (`Enter`, `Z`, `X`, and four-way arrow walks) to start gameplay, advance dialogue, walk maps, and toggle menus while sampling CPU%, working set, peak working set, handles, and GPU/VRAM.
  4. **Pacing Telemetry (`wolf-desktop.exe`):** Graceful `CloseMainWindow()` flushes `--pacing-log` per-frame CSVs (skipping the first 60 warm-up frames per run), pooling ~3,812–3,884 frames across the 5 iterations to compute real frame interval, jitter (`|interval - median|`), render, tick, and input-to-present (`winit` input event to next swapchain present) distributions. `Game.exe` is uninstrumented and is marked `—`.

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
| **Cold Startup (Median TTI)** | **80.5 ms** *(min 76.8)* | 301.1 ms *(min 298.2)* | 314.3 ms *(min 299.6)* |
| **Idle CPU (1 core = 100%)** | **44.0 ± 27.1%** | 47.7 ± 6.9% | 196.7 ± 16.1% |
| **Active Gameplay CPU** | **20.7 ± 7.0%** | 25.6 ± 1.9% | 156.3 ± 10.0% |
| **Idle Working Set / Private** | 445.8 / 458.4 MiB | 433.0 / 494.4 MiB | **215.1 / 202.9 MiB** |
| **Active Working Set / Private** | 411.8 / 487.1 MiB | 429.0 / 548.1 MiB | **208.9 / 231.4 MiB** |
| **Peak Working Set** | 479.5 ± 15.2 MiB | 502.3 ± 9.7 MiB | **266.7 ± 3.3 MiB** |
| **Active VRAM / GPU Utilization** | 108.0 MiB / 6.9% | **95.7 MiB** / 18.1% | — *(CPU only)* |
| **Handles (Idle → Active)** | 21→23 GDI / 39→40 USER | **13→13 GDI / 15→15 USER** | 16→16 GDI / 16→16 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.67 ms *(3,812 frames)* | 16.64 ms *(3,870 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.64 / 2.26 / 10.49 ms | **0.54 / 2.29 / 6.85 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **0.75 / 3.39 ms** | 5.02 / 9.02 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.14 / 2.80 ms | 0.14 / 2.64 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **8.89 / 16.14 / 17.33 ms** | 12.03 / 17.22 / 19.42 ms |

  </div>

  <div id="bench-detail-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **141.5 ms** *(min 137.2)* | 285.1 ms *(min 271.7)* | 284.2 ms *(min 281.9)* |
| **Idle CPU (1 core = 100%)** | 17.4 ± 6.9% | **16.1 ± 1.9%** | 16.7 ± 1.8% |
| **Active Gameplay CPU** | 22.3 ± 3.7% | **15.4 ± 1.3%** | 56.4 ± 4.9% |
| **Idle Working Set / Private** | 111.5 / 102.4 MiB | 173.9 / 242.0 MiB | **78.4 / 65.4 MiB** |
| **Active Working Set / Private** | 142.0 / 151.9 MiB | 245.1 / 322.7 MiB | **91.9 / 80.2 MiB** |
| **Peak Working Set** | 176.3 ± 4.0 MiB | 250.8 ± 15.2 MiB | **97.5 ± 0.1 MiB** |
| **Active VRAM / GPU Utilization** | **57.5 MiB** / 4.0% | 101.8 MiB / 8.8% | — *(CPU only)* |
| **Handles (Idle → Active)** | 18→21 GDI / 20→20 USER | **13→13 GDI / 15→15 USER** | 16→16 GDI / 16→16 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.66 ms *(3,866 frames)* | 16.68 ms *(3,863 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.43 / 1.46 / 6.82 ms | **0.53 / 1.83 / 6.73 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.21 / 2.71 ms** | 4.69 / 6.75 ms |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.20 / 3.04 ms | 0.20 / 3.03 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **9.95 / 16.61 / 17.38 ms** | 13.14 / 17.53 / 21.62 ms |

  </div>

  <div id="bench-detail-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **61.5 ms** *(min 55.8)* | 208.2 ms *(min 203.6)* | 206.4 ms *(min 202.5)* |
| **Idle CPU (1 core = 100%)** | **12.2 ± 6.3%** | 18.2 ± 5.2% | 76.9 ± 12.1% |
| **Active Gameplay CPU** | **15.5 ± 5.0%** | 25.2 ± 2.3% | 41.4 ± 7.4% |
| **Idle Working Set / Private** | 111.3 / 106.5 MiB | 187.5 / 278.1 MiB | **84.7 / 70.6 MiB** |
| **Active Working Set / Private** | 136.5 / 122.5 MiB | 212.8 / 300.3 MiB | **87.4 / 73.5 MiB** |
| **Peak Working Set** | 141.1 ± 17.8 MiB | 219.1 ± 14.2 MiB | **90.4 ± 0.3 MiB** |
| **Active VRAM / GPU Utilization** | **37.6 MiB** / 4.2% | 120.9 MiB / 8.1% | — *(CPU only)* |
| **Handles (Idle → Active)** | 21→24 GDI / 39→40 USER | **13→13 GDI / 15→15 USER** | 16→16 GDI / 16→16 USER |
| **Frame Interval Median (5 runs)** | — *(uninstrumented)* | 16.65 ms *(3,884 frames)* | 16.66 ms *(3,872 frames)* |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.45 / 1.65 / 6.09 ms | **0.46 / 1.46 / 2.48 ms** |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | **1.41** / 12.98 ms | 1.73 / **4.41 ms** |
| **Simulation Tick (P50 / P99)** | — *(uninstrumented)* | 0.14 / 0.97 ms | 0.15 / 1.00 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | **10.16 / 16.93** / 19.55 ms | 11.01 / 17.32 / **18.32 ms** |

  </div>
</div>

## Interpreting the Trade-Offs

- **CPU Usage Across Workloads:** EasyWolf Hardware keeps simulation ticks at `0.14–0.20 ms` median and uses 31% less active CPU than `Game.exe` on Mad Father Freeware (`15.4%` vs `22.3%`). On Rewot.16, Hardware stays close to `Game.exe` during both the looping H.264 title screen (`47.7%` vs `44.0%`, with a quarter of the run-to-run variance) and active play (`25.6%` vs `20.7%`), while `Game.exe` holds an edge on Official Sample (`15.5%` vs `25.2%` active).

- **Integrated vs. Discrete GPU Default (`--gpu-power`):** On Windows, EasyWolf Hardware selects DirectX 12 first with `--gpu-power low` and `MemoryHints::MemoryUsage`, running on the integrated AMD Radeon GPU rather than waking the discrete RTX 3060. That keeps dedicated VRAM at `95.7–120.9 MiB` (11% below `Game.exe`'s `108.0 MiB` on Rewot.16) and OS handles at `13 GDI / 15 USER` across every title, while trading higher integrated GPU utilization (`8.1–18.1%` vs `4.0–6.9%` on `Game.exe`) and shared system-RAM backing on unified-memory GPUs. Pass `--gpu-power high` to target a discrete GPU instead.

- **Software Renderer Trade-Off:** `--renderer software` reduces peak working set by 36% to 45% and active private commit by 40% to 52% relative to `Game.exe` across all three titles while removing GPU and VRAM dependencies, at the cost of higher CPU usage on picture-heavy scenes (`156.3%` active CPU on Rewot.16 vs `25.6%` in Hardware mode).

- **Idle vs. Active CPU Differences:** On Rewot.16, the looping H.264 title video runs higher CPU during the 3 s idle window (`47.7%` Hardware, `196.7%` Software) before dropping once scripted gameplay advances past the title (`25.6%` Hardware, `156.3%` Software). On Official Sample in Software mode, the title screen's scrolling camera likewise uses more CPU idle (`76.9%`) than during dialogue pauses in active play (`41.4%`).

- **Frame Pacing & Tail Latency:** EasyWolf holds a `16.64–16.68 ms` median frame interval across all three titles with median input-to-present latency of `8.89–10.16 ms` in Hardware mode (`11.01–13.14 ms` in Software mode) and P99 input-to-present under `20 ms` across all three games in Hardware mode (`17.33–19.55 ms`). On Official Sample, Hardware render P50 (`1.41 ms`) beats Software (`1.73 ms`), while occasional scene-transition GPU uploads still produce a `12.98 ms` P99 render tail vs `4.41 ms` in Software. In default timer-driven mode, `FixedTimestep` caps catch-up ticks to 5 (`83.33 ms`) to prevent simulation runaway after stalls; `--tick-source vsync` is also available to lock ticks to integer sub-multiples of vblank on 120–240 Hz displays.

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
