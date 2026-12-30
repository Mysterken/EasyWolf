# Comparative Benchmark Summary

Detailed bare-metal Windows 11 measurements comparing official WOLF RPG Editor `Game.exe` (32-bit Win32) against native 64-bit EasyWolf (`wolf-desktop.exe`) in Hardware WGPU and Software (`--renderer software`) modes across three publicly available freeware titles.

---

## Test Environment and Methodology

All Windows measurements below were taken on 2026-12-29 on real hardware, without Wine or emulation:

- **Host Machine:** desktop PC, AMD Ryzen 7 5700X (8 cores, 16 threads), 16 GB RAM, Intel Arc B570 (driver `32.0.101.9261`), 2560 × 1440 display at 240 Hz, Windows 11 Pro (Build 26300).

- **Build Under Test:** EasyWolf commit `661928c226de` (version 0.2.0), `rustc 1.101.0 (4fe83d837 2026-12-22)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `7e58f53988af6308`). Default settings: `--tick-source auto`, `--frame-latency 1`, `--gpu-power low`.

- **Tested Runtimes:**
  - **Official `Game.exe`:** Shipped 32-bit Win32 PE executable running under standard WoW64 (DirectX 9 / DxLib multimedia library + Win32 GDI).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit binary presenting through WGPU (DirectX 12 on the Arc B570).
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit binary using the CPU `softbuffer` presenter.

- **Staging & Scripted Input Protocol:** `tools/benchmark_windows.py` copies the binary and the game to a temporary folder with `Start=0` and `WindowModeFlag=1` in the copied `Game.ini`, leaving the original folder untouched, then `tools/benchmark_runner.ps1` runs `N = 5` iterations per program:
  1. **Cold Startup:** Time from process start to the first visible window (at least 160 × 120 px). The first run of a freshly copied program can include a one-time antivirus scan.
  2. **Idle Phase (3.0 s):** After a 2.5 s settle window (and waiting past `Game.exe` startup banners), the runner samples `TotalProcessorTime` CPU% (`100%` = one logical core), Working Set (resident RAM), Private Commit (committed private virtual memory), `GetGuiResources` GDI/USER handles, and Windows Performance Data Helper (PDH) GPU/VRAM counters.
  3. **Active Gameplay Phase (24 to 40 s):** The runner brings the window to the front, enters the scene, and replays the game's [keyboard script](../benchmarks.md#what-the-scripts-do) through Win32 `SendInput` while sampling CPU, working set and handles. Graphics card use and video memory are read once a second through the whole script, for both players: the tables give the mean use and the highest video memory. The window picture is taken after sampling.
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
| **Cold Startup: median (min, first run)** | 88.1 ms (86.1, 1696.2) | 152.9 ms (150.5, 524.2) | 152.8 ms (150.8, 160.3) |
| **Idle CPU (1 core = 100%)** | 46.9 ± 7.1% | 17.8 ± 1.1% | 83.6 ± 2.8% |
| **Active Gameplay CPU** | 27.6 ± 0.9% | 10.7 ± 1.0% | 18.2 ± 0.7% |
| **Idle Working Set / Private** | 469.7 / 496.0 MiB | 262.4 / 309.1 MiB | 197.7 / 177.6 MiB |
| **Active Working Set / Private** | 404.9 / 443.0 MiB | 257.8 / 338.8 MiB | 193.3 / 183.8 MiB |
| **Peak Working Set** | 495.1 ± 0.3 MiB | 277.6 ± 1.4 MiB | 209.8 ± 0.7 MiB |
| **Idle VRAM / GPU** | 90.9 MiB / 4.2% | 55.6 MiB / 5.0% | — *(CPU only)* |
| **VRAM peak / GPU mean in play** | 88.9 MiB / 2.0% | 88.2 MiB / 1.6% | — *(CPU only)* |
| **Handles GDI, USER (Idle → Active)** | 22→22, 29→29 | 13→13, 18→18 | 16→16, 19→19 |
| **Frames Presented (5 runs)** | — *(uninstrumented)* | 2,973 | 1,543 |
| **Frame Interval (P50 / P99)** | — *(uninstrumented)* | 4.17 / 17.07 ms | 4.43 / 18.17 ms |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.02 / 1.04 / 12.90 ms | 0.44 / 12.45 / 13.74 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 0.33 / 1.66 ms | 1.08 / 5.95 ms |
| **Tick Time per Frame (P95 / P99)** | — *(uninstrumented)* | 0.18 / 1.59 ms | 0.21 / 1.85 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | 9.95 / 17.93 / 23.69 ms | 11.50 / 25.52 / 32.01 ms † |

  </div>

  <div id="bench-detail-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup: median (min, first run)** | 152.6 ms (149.9, 568.4) | 107.3 ms (105.9, 471.9) | 106.8 ms (105.2, 113.3) |
| **Idle CPU (1 core = 100%)** | 38.4 ± 4.9% | 17.6 ± 8.4% | 26.1 ± 8.9% |
| **Active Gameplay CPU** | 34.7 ± 1.1% | 12.0 ± 0.5% | 30.1 ± 1.6% |
| **Idle Working Set / Private** | 131.2 / 144.9 MiB | 142.5 / 172.4 MiB | 89.0 / 68.8 MiB |
| **Active Working Set / Private** | 160.0 / 174.6 MiB | 179.6 / 243.6 MiB | 118.4 / 98.0 MiB |
| **Peak Working Set** | 183.6 ± 2.4 MiB | 188.0 ± 1.2 MiB | 120.9 ± 1.8 MiB |
| **Idle VRAM / GPU** | 47.5 MiB / 2.0% | 37.6 MiB / 10.6% | — *(CPU only)* |
| **VRAM peak / GPU mean in play** | 80.3 MiB / 2.4% | 71.5 MiB / 2.1% | — *(CPU only)* |
| **Handles GDI, USER (Idle → Active)** | 18→21, 27→28 | 13→13, 18→18 | 16→16, 19→19 |
| **Frames Presented (5 runs)** | — *(uninstrumented)* | 5,250 | 4,126 |
| **Frame Interval (P50 / P99)** | — *(uninstrumented)* | 4.16 / 4.33 ms | 4.11 / 5.22 ms |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.02 / 0.08 / 0.97 ms | 0.32 / 0.83 / 1.11 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 0.66 / 1.02 ms | 2.83 / 3.29 ms |
| **Tick Time per Frame (P95 / P99)** | — *(uninstrumented)* | 0.16 / 0.39 ms | 0.12 / 0.37 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | 8.31 / 16.70 / 17.80 ms | 12.33 / 19.92 / 19.92 ms † |

  </div>

  <div id="bench-detail-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) |
| :--- | :--- | :--- | :--- |
| **Cold Startup: median (min, first run)** | 73.5 ms (73.4, 673.7) | 107.0 ms (105.8, 504.1) | 107.5 ms (105.7, 116.8) |
| **Idle CPU (1 core = 100%)** | 26.4 ± 2.0% | 11.3 ± 2.5% | 19.6 ± 3.4% |
| **Active Gameplay CPU** | 29.4 ± 0.5% | 17.8 ± 0.4% | 16.7 ± 2.1% |
| **Idle Working Set / Private** | 123.9 / 136.1 MiB | 132.1 / 150.6 MiB | 77.3 / 55.2 MiB |
| **Active Working Set / Private** | 139.9 / 161.3 MiB | 146.6 / 184.9 MiB | 83.2 / 61.0 MiB |
| **Peak Working Set** | 142.8 ± 0.7 MiB | 149.5 ± 1.3 MiB | 85.7 ± 0.1 MiB |
| **Idle VRAM / GPU** | 60.3 MiB / 1.1% | 25.7 MiB / 3.1% | — *(CPU only)* |
| **VRAM peak / GPU mean in play** | 86.8 MiB / 1.2% | 43.4 MiB / 6.6% | — *(CPU only)* |
| **Handles GDI, USER (Idle → Active)** | 21→24, 29→29 | 13→13, 18→18 | 16→16, 19→19 |
| **Frames Presented (5 runs)** | — *(uninstrumented)* | 23,240 | 15,077 |
| **Frame Interval (P50 / P99)** | — *(uninstrumented)* | 4.19 / 17.17 ms | 4.20 / 16.82 ms |
| **Present Jitter (P50 / P95 / P99)** | — *(uninstrumented)* | 0.05 / 12.63 / 12.98 ms | 0.30 / 12.49 / 12.62 ms |
| **Render Time (P50 / P99)** | — *(uninstrumented)* | 0.44 / 1.34 ms | 0.27 / 2.22 ms |
| **Tick Time per Frame (P95 / P99)** | — *(uninstrumented)* | 0.10 / 0.13 ms | 0.09 / 0.13 ms |
| **Input-to-Present (P50 / P95 / P99)** | — *(uninstrumented)* | 11.16 / 17.18 / 17.87 ms † | 10.28 / 17.96 / 18.47 ms |

  </div>
</div>

## Interpreting the Trade-Offs

- **CPU during play:** Both EasyWolf renderers use less CPU than `Game.exe` in all three scenes: Hardware 39% to 66% less, Software 13% to 43% less.

- **CPU on the title screen:** Hardware is below `Game.exe` on all three titles. Software is below it on the sample game and Mad Father and above it on Rewot.16: `84%` against `47%`. That title screen plays a video at 1024 × 576, and the software renderer draws the whole picture on the CPU on every tick, also when the video has not moved on. On Mad Father the runs differ widely (`17.6 ± 8.4%` Hardware).

- **Memory:** Software has a lower peak working set than `Game.exe` on all three titles (by 34% to 58%) and less private commit (by 44% to 62%). Hardware is far lower on Rewot.16, but its peak is 5% higher on the sample game and 2% higher on Mad Father, and its private commit is 15% and 40% higher there.

- **Startup:** `Game.exe` opens its window sooner on the sample game (`74` against `107 ms`) and on Rewot.16 (`88` against `153 ms`). EasyWolf is sooner on Mad Father (`107` against `153 ms`).

- **GPU:** Hardware needs less video memory than `Game.exe` on the sample game (`43` against `87 MiB` at the highest) and Mad Father (`72` against `80 MiB`), and the same on Rewot.16 (`88` against `89 MiB`). During play it uses less of the graphics card on Rewot.16 and Mad Father (`1.6%` and `2.1%` against `2.0%` and `2.4%`), but more on the sample game (`6.6%` against `1.2%`). On the title screens `Game.exe` uses less on all three: `1.1%`, `4.2%` and `2.0%` against `3.1%`, `5.0%` and `10.6%`.

- **Frame pacing:** While the picture changes, both renderers present a frame every `4.1` to `4.4 ms` at the median, the 240 Hz refresh of this display, and the game runs at 60 ticks per second. Median input-to-present time is `8.3` to `11.2 ms` with Hardware and `10.3` to `12.3 ms` with Software. The cells marked † come from a separate measurement, in which 0.1.0 and 0.2.0 took turns and the key presses were spread across the tick: the sample game with Hardware `11.2 ms` against `12.4` for 0.1.0, Rewot.16 with Software `11.5 ms` against `12.0`, Mad Father with Software `12.3 ms` against `10.4`. Runs of one version differ by about as much as the two versions do, so no case is shown to be slower than 0.1.0. A difference of about 1 ms cannot be ruled out, and on Rewot.16 the slowest key took longer in 0.2.0 (`32 ms` against `21`, one key in 45).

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
