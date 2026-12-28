# Comparative Benchmark Summary

Detailed bare-metal Windows 11 measurements comparing official WOLF RPG Editor `Game.exe` (32-bit Win32) against native 64-bit EasyWolf (`wolf-desktop.exe`) in Hardware WGPU and Software (`--renderer software`) modes across three publicly available freeware titles.

---

## Test Environment and Methodology

All Windows measurements below were taken on 2026-12-25 on real hardware, without Wine or emulation:

- **Host Machine:** desktop PC, AMD Ryzen 7 5700X (8 cores, 16 threads), 16 GB RAM, Intel Arc B570 (driver `32.0.101.9261`), 2560 × 1440 display at 240 Hz, Windows 11 Pro (Build 26300).

- **Build Under Test:** EasyWolf commit `0e481fd97f88`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `791ed78b0a98ab14`). Default settings: `--tick-source auto`, `--frame-latency 1`, `--gpu-power low`.

- **Tested Runtimes:**
  - **Official `Game.exe`:** Shipped 32-bit Win32 PE executable running under standard WoW64 (DirectX 9 / DxLib multimedia library + Win32 GDI).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit binary presenting through WGPU (DirectX 12 on the Arc B570).
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit binary using the CPU `softbuffer` presenter.

- **Staging & Scripted Input Protocol:** `tools/benchmark_windows.py` copies the binary and the game to a temporary folder with `Start=0` and `WindowModeFlag=1` in the copied `Game.ini`, leaving the original folder untouched, then `tools/benchmark_runner.ps1` runs `N = 5` iterations per program:
  1. **Cold Startup:** Time from process start to the first visible window (at least 160 × 120 px). The first run of a freshly copied program can include a one-time antivirus scan.
  2. **Idle Phase (3.0 s):** After a 2.5 s settle window (and waiting past `Game.exe` startup banners), the runner samples `TotalProcessorTime` CPU% (`100%` = one logical core), Working Set (resident RAM), Private Commit (committed private virtual memory), `GetGuiResources` GDI/USER handles, and Windows Performance Data Helper (PDH) GPU/VRAM counters.
  3. **Active Gameplay Phase (24 to 40 s):** The runner brings the window to the front, enters the scene, and replays the game's [keyboard script](../benchmarks.md#what-the-scripts-do) through Win32 `SendInput` while sampling CPU, working set and handles. Graphics card use and video memory in these tables are one reading taken right after the scripted input ends, on a still screen, for both players: they describe neither the title animation nor movement. The window picture is taken after sampling.
  4. **Pacing Telemetry (`wolf-desktop.exe`):** `--pacing-log` records every presented frame, and only the frames inside the sampled gameplay window are kept, pooled over the 5 runs. It gives the frame interval, jitter (`|interval - median|`), render time, tick time per presented frame and input-to-present time. `Game.exe` has no such log and is marked `—`.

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
| **Cold Startup: median (min, first run)** | 86.4 ms (74.3, 1787.5) | 197.7 ms (181.2, 1569.7) | 186.0 ms (185.6, 211.6) |
| **Idle CPU (1 core = 100%)** | 45.8 ± 7.3% | 16.5 ± 0.9% | 87.8 ± 3.0% |
| **Active Gameplay CPU** | 28.1 ± 1.1% | 13.2 ± 1.1% | 17.8 ± 0.4% |
| **Idle Working Set / Private** | 469.7 / 496.1 MiB | 268.4 / 388.9 MiB | 195.6 / 175.9 MiB |
| **Active Working Set / Private** | 404.6 / 442.6 MiB | 261.8 / 463.9 MiB | 190.6 / 181.0 MiB |
| **Peak Working Set** | 494.8 ± 0.5 MiB | 287.4 ± 5.0 MiB | 207.1 ± 0.6 MiB |
| **Idle VRAM / GPU** | 90.9 MiB / 4.3% | 132.0 MiB / 10.3% | — *(CPU only)* |
| **VRAM / GPU after the script** | 75.7 MiB / 2.0% | 204.7 MiB / 6.4% | — *(CPU only)* |
| **Handles GDI, USER (Idle → Active)** | 22→22, 26→26 | 13→13, 19→19 | 16→16, 19→19 |
| **Frames Presented (5 runs)** | — *(uninstrumented)* | 28,677 | 8,145 |
| **Frame Interval (P50 / P99)** | — *(uninstrumented)* | 4.17 / 4.47 ms | 16.65 / 17.11 ms |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.01 / 0.24 / 0.37 ms | 0.10 / 12.60 / 13.04 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 0.11 / 1.12 ms | 0.67 / 4.17 ms |
| **Tick Time per Frame (P95 / P99)** | — *(uninstrumented)* | 0.15 / 0.17 ms | 0.17 / 0.56 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | 12.00 / 16.62 / 19.79 ms | 11.98 / 22.81 / 30.29 ms |

  </div>

  <div id="bench-detail-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup: median (min, first run)** | 152.5 ms (147.6, 573.4) | 121.8 ms (120.4, 903.0) | 121.3 ms (120.7, 125.9) |
| **Idle CPU (1 core = 100%)** | 46.3 ± 13.2% | 17.5 ± 8.1% | 23.2 ± 4.3% |
| **Active Gameplay CPU** | 35.7 ± 1.0% | 17.7 ± 1.1% | 30.9 ± 0.5% |
| **Idle Working Set / Private** | 131.1 / 144.3 MiB | 143.7 / 231.8 MiB | 87.7 / 67.7 MiB |
| **Active Working Set / Private** | 159.7 / 173.7 MiB | 238.7 / 423.5 MiB | 163.8 / 143.0 MiB |
| **Peak Working Set** | 187.0 ± 6.8 MiB | 243.0 ± 5.2 MiB | 179.2 ± 0.2 MiB |
| **Idle VRAM / GPU** | 47.5 MiB / 2.0% | 97.7 MiB / 10.1% | — *(CPU only)* |
| **VRAM / GPU after the script** | 76.0 MiB / 2.4% | 194.1 MiB / 5.0% | — *(CPU only)* |
| **Handles GDI, USER (Idle → Active)** | 18→21, 25→26 | 13→13, 19→19 | 16→16, 19→19 |
| **Frames Presented (5 runs)** | — *(uninstrumented)* | 40,804 | 13,230 |
| **Frame Interval (P50 / P99)** | — *(uninstrumented)* | 4.17 / 4.44 ms | 16.59 / 17.02 ms |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.01 / 0.22 / 0.33 ms | 0.16 / 12.81 / 13.13 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 0.36 / 0.71 ms | 2.87 / 3.41 ms |
| **Tick Time per Frame (P95 / P99)** | — *(uninstrumented)* | 0.13 / 0.14 ms | 0.14 / 0.23 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | 8.55 / 16.64 / 16.90 ms | 12.15 / 19.84 / 20.18 ms |

  </div>

  <div id="bench-detail-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup: median (min, first run)** | 71.9 ms (57.4, 694.1) | 107.0 ms (105.7, 634.9) | 107.4 ms (106.1, 125.5) |
| **Idle CPU (1 core = 100%)** | 24.7 ± 1.7% | 17.3 ± 9.4% | 21.1 ± 3.9% |
| **Active Gameplay CPU** | 28.4 ± 0.5% | 19.3 ± 0.6% | 14.3 ± 2.5% |
| **Idle Working Set / Private** | 123.7 / 136.8 MiB | 133.9 / 221.1 MiB | 75.8 / 53.8 MiB |
| **Active Working Set / Private** | 138.2 / 162.1 MiB | 148.3 / 271.3 MiB | 81.8 / 60.1 MiB |
| **Peak Working Set** | 142.5 ± 0.3 MiB | 161.2 ± 6.5 MiB | 84.2 ± 0.6 MiB |
| **Idle VRAM / GPU** | 60.3 MiB / 1.1% | 98.6 MiB / 12.8% | — *(CPU only)* |
| **VRAM / GPU after the script** | 86.8 MiB / 1.2% | 131.5 MiB / 13.9% | — *(CPU only)* |
| **Handles GDI, USER (Idle → Active)** | 21→24, 26→26 | 13→13, 19→21 | 16→16, 19→19 |
| **Frames Presented (5 runs)** | — *(uninstrumented)* | 47,968 | 21,947 |
| **Frame Interval (P50 / P99)** | — *(uninstrumented)* | 4.17 / 4.45 ms | 4.52 / 16.84 ms |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.02 / 0.22 / 0.33 ms | 0.68 / 12.22 / 12.32 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 0.37 / 1.07 ms | 0.25 / 2.03 ms |
| **Tick Time per Frame (P95 / P99)** | — *(uninstrumented)* | 0.06 / 0.09 ms | 0.07 / 0.10 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | 8.31 / 16.63 / 16.67 ms | 10.46 / 17.13 / 18.55 ms |

  </div>
</div>

## Interpreting the Trade-Offs

- **CPU during play:** Both EasyWolf renderers use less CPU than `Game.exe` in all three scenes: Hardware 32% to 53% less, Software 13% to 50% less.

- **CPU on the title screen:** Hardware stays below `Game.exe` on all three titles, although its spread between runs is wide on the sample game (`17.3 ± 9.4%`). Software is below `Game.exe` on the sample game and Mad Father and above it on Rewot.16: `88%` against `46%`. That title screen plays a video at 1024 × 576, and the software renderer draws the whole picture on the CPU on every tick, also when the video has not moved on.

- **Memory:** Software has a lower peak working set than `Game.exe` on all three titles (by 4% to 58%) and less private commit (by 18% to 63%). Hardware is lower only on Rewot.16's working set; on the two smaller games its peak is 13% to 30% higher, and its private commit is higher on all three, up to 2.4 times on Mad Father.

- **Startup:** `Game.exe` opens its window sooner on Rewot.16 and the sample game. EasyWolf is sooner on Mad Father.

- **GPU:** Hardware uses more of the graphics card than `Game.exe`: `5.0%` to `13.9%` against `1.2%` to `2.4%` in the reading taken on the still screen right after the script, and `131` to `205 MiB` of video memory against `76` to `87 MiB`.

- **Frame pacing:** Hardware presents a frame every `4.17 ms` at the median, the 240 Hz refresh of this display, while the game runs at 60 ticks per second. Software ranges from `4.52 ms` (sample) to `16.65 ms` (Rewot.16). Median input-to-present time is `8.3` to `12.2 ms`.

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
