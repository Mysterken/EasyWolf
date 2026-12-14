# Empirical Performance Benchmarks

Reproducible performance measurements comparing the official WOLF RPG Editor runtime (`Game.exe`) against native EasyWolf (`wolf-desktop.exe`) on bare-metal Windows 11, paired with deterministic headless frame profiling (`just bench`) and save deserialization timings (`show_save`). All numbers on this page are taken directly from [`docs/public/data/benchmark_results.json`](data/benchmark_results.json).

---

## Subsystem Directory

| Subsection | Scope |
| :--- | :--- |
| [Comparative Summary](explanation/bench_summary.md) | Full idle and active gameplay tables across all three games, CPU/GPU usage, pacing jitter, and input-to-present latency |
| [Memory Architecture & Cache Budgets](explanation/bench_memory.md) | Idle, active, and peak working sets, private commit, dedicated VRAM, handle counts, and LRU eviction ceilings |
| [Save State Pipeline](explanation/bench_saves.md) | Two-tier save deserialization (`NativeSaveCipher` + `NativeSave::parse`), measured CLI timings, and atomic disk writes |

> [!NOTE]
> **Strict Verification Policy:** Every number below is directly measured on real builds with zero synthesized or extrapolated values. Metrics requiring engine-side instrumentation (`Game.exe` internal frame jitter and input-to-present latency) are marked `—` rather than estimated, and `Game.exe` save timing is omitted on the save pipeline page. EasyWolf distributes no game files; all three benchmark titles are publicly available freeware downloads.

## Test Environment & Reproducibility Metadata

- **Host OS & CPU:** Microsoft Windows 11 Pro (Build 26300), AMD Ryzen 7 4800H (16 logical threads; 8 threads exposed to WSL2 Linux for headless runs).

- **Host GPUs & Display:** AMD Radeon Graphics (driver `30.0.13036.2`, active 240 Hz display) and NVIDIA GeForce RTX 3060 Laptop GPU (driver `32.0.15.8157`).

- **Engine Build:** EasyWolf commit `a1f0f9584a1a`, compiled with `rustc 1.100.0 (0ef1bc386 2026-11-09)` (`--release --locked`, target `x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `d3e693ed70b1cfb2`). Measured under that commit's defaults (`--tick-source timer`, `--spin-ms 0`, `--gpu-power low`, DirectX 12 first on Windows with `MemoryHints::MemoryUsage`; current builds default to `--tick-source auto` and `--frame-latency 1`).

- **Windows Execution Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files to local Windows NTFS storage (avoiding WSL 9P overhead) with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini`, then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine (`Game.exe`, `wolf-desktop.exe`, and `wolf-desktop.exe --renderer software`). Each iteration measures cold launch to first visible window (TTI), samples 3.0 s idle on the title screen, focuses the window (`5/5` verified runs), drives Continue -> Load Slot into live map gameplay, and replays 8.0 s of scripted gameplay input via Win32 `SendInput` (derived from recorded `.ewbug.zip` gameplay recordings).

## Public Freeware Benchmark Lineup

| Title | Engine Era | Workload Profile |
| :--- | :--- | :--- |
| **Rewot.16** | WOLF RPG v3.634 | Heavyweight modern RPG: 368 MB on disk, 591 image assets (`Picture/` + `CharaChip/`), multi-layer animated UI, large UTF-8 databases |
| **Mad Father (Original Freeware)** | WOLF RPG v2.x | Classic horror-adventure (`ver 2.08` freeware release, not the commercial remake): 41 MB encrypted `Data.wolf` archive, Shift-JIS text, 340 image assets |
| **Official WOLF RPG Sample** | WOLF RPG v3.691 | Lightweight v3.x baseline (`Wolfarl's Sample Game`, installed via `just setup-samples`): 83 image assets, uncompressed `Data/` tree |

## Bare-Metal Windows Summary (Idle & Active Gameplay)

Measurements across `N = 5` bare-metal Windows 11 iterations. CPU% is normalized so `100%` equals one full logical core; values above `100%` reflect multi-threaded CPU activity across Rayon, audio, and renderer/driver threads. Cold Startup reports the 5-run median (iteration 0 on a newly staged path can include a one-time Windows Defender scan; full per-iteration samples are in [`benchmark_results.json`](data/benchmark_results.json)). EasyWolf pacing metrics (`Present Jitter = |interval - median|`, `Input-to-Present = winit input event to next present`) are pooled across all 5 runs after skipping the first 60 warm-up frames per run.

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-summary-rewot" role="tab" aria-selected="true">
      <span class="bench-pill-title">Rewot.16 (v3.634)</span>
      <span class="bench-pill-sub">Heavyweight RPG · 591 Image Assets</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-summary-madfather" role="tab" aria-selected="false">
      <span class="bench-pill-title">Mad Father Freeware (v2.x)</span>
      <span class="bench-pill-sub">Encrypted Data.wolf · 340 Image Assets</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-summary-sample" role="tab" aria-selected="false">
      <span class="bench-pill-title">Official Sample (v3.691)</span>
      <span class="bench-pill-sub">Lightweight Baseline · 83 Image Assets</span>
    </button>
  </div>

  <div id="bench-summary-rewot" class="bench-table-panel active" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **93.6 ms** | 234.6 ms | 251.3 ms | `Game.exe` opens 2.5–2.7× faster than EasyWolf |
| **Active Gameplay CPU** | 37.6 ± 1.8% | **13.2 ± 1.5%** | 29.8 ± 1.7% | **-65% active CPU in Hardware** and **-21% in Software** during 16th-floor cutscene |
| **Idle CPU (1 core = 100%)** | 63.5 ± 10.3% | **33.5 ± 2.6%** | 176.6 ± 10.5% | **-47% idle CPU in Hardware** (planar GPU YUV420 title video decode) |
| **Idle Working Set (RAM)** | 451.4 ± 16.4 MiB | 312.5 ± 6.5 MiB | **184.2 ± 0.8 MiB** | **-31% WS in Hardware**, **-59% in Software** |
| **Active Working Set (RAM)** | 393.3 ± 16.1 MiB | 372.0 ± 6.2 MiB | **174.7 ± 0.4 MiB** | **-5% WS in Hardware**, **-56% in Software** |
| **Peak Working Set (RAM)** | 482.9 ± 16.3 MiB | 397.7 ± 5.1 MiB | **194.9 ± 0.3 MiB** | **-18% Peak WS in Hardware**, **-60% in Software** |
| **Active Dedicated VRAM / GPU** | **117.0 MiB** (5.8% GPU) | 127.6 MiB (**3.8% GPU**) | — *(CPU only)* | **-34% GPU%** vs `Game.exe` while handling picture/sprite layers |
| **Handles (Active GDI / USER)** | 22 GDI / 39 USER | **13 GDI / 17 USER** | 16 GDI / 18 USER | **-41% GDI / -56% USER** in Hardware |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.46 / 14.94 ms | 0.55 / **6.25 ms** | Pooled across 5 runs: 1,389 (HW, static-skipped) / 4,801 (SW) frames |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **9.95 / 30.93 ms** | 12.13 / 31.58 ms | Sub-10 ms median input response in Hardware mode |

  </div>

  <div id="bench-summary-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **147.6 ms** | 190.3 ms | 188.6 ms | `Game.exe` opens 1.3× faster than EasyWolf |
| **Active Gameplay CPU** | 46.2 ± 3.5% | **13.3 ± 2.1%** | 38.4 ± 1.3% | **-71% CPU in Hardware**, **-17% CPU in Software** during 2F East Hall gameplay |
| **Idle CPU (1 core = 100%)** | 48.0 ± 5.8% | **15.0 ± 0.7%** | 17.8 ± 2.5% | **-69% idle CPU in Hardware**, **-63% in Software** |
| **Idle Working Set (RAM)** | 113.4 ± 2.0 MiB | 164.3 ± 0.1 MiB | **60.3 ± 0.1 MiB** | **-47% Idle WS in Software**; Hardware includes DX12 driver state |
| **Active Working Set (RAM)** | 136.2 ± 2.2 MiB | 207.1 ± 0.5 MiB | **71.7 ± 0.4 MiB** | **-47% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 166.3 ± 2.2 MiB | 212.7 ± 0.4 MiB | **74.7 ± 1.4 MiB** | **-55% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **51.5 MiB** (4.5% GPU) | 143.3 MiB (**1.7% GPU**) | — *(CPU only)* | **-62% GPU%** vs `Game.exe` during East Hall exploration |
| **Handles (Active GDI / USER)** | 17 GDI / 19 USER | **13 GDI / 17 USER** | 16 GDI / 18 USER | **-24% GDI / -11% USER** in Hardware; flat across idle/active |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | **0.39** / 9.39 ms | 0.43 / **7.07 ms** | Pooled across 5 runs: 3,091 (HW, static-skipped) / 4,800 (SW) frames |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **10.79** / 23.91 ms | 12.51 / **20.73 ms** | ~10.8 ms median / ~21–24 ms P99 input response |

  </div>

  <div id="bench-summary-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **76.4 ms** | 155.4 ms | 147.2 ms | `Game.exe` opens 1.9–2.0× faster than EasyWolf |
| **Active Gameplay CPU** | 38.8 ± 0.8% | **17.8 ± 2.5%** | 27.6 ± 1.2% | **-54% CPU in Hardware**, **-29% CPU in Software** during Map 3 + battle |
| **Idle CPU (1 core = 100%)** | 32.3 ± 2.6% | **14.0 ± 2.0%** | 27.4 ± 1.1% | **-57% idle CPU in Hardware**, **-15% in Software** |
| **Idle Working Set (RAM)** | 112.0 ± 16.7 MiB | 167.4 ± 1.8 MiB | **60.8 ± 0.3 MiB** | **-46% Idle WS in Software mode** |
| **Active Working Set (RAM)** | 142.8 ± 16.5 MiB | 182.7 ± 3.0 MiB | **64.2 ± 0.6 MiB** | **-55% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 143.2 ± 16.5 MiB | 185.2 ± 2.8 MiB | **65.8 ± 0.7 MiB** | **-54% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **35.1 MiB** (**4.9% GPU**) | 127.3 MiB (11.2% GPU) | — *(CPU only)* | Fixed WGPU DX12 baseline (~127 MiB VRAM) |
| **Handles (Active GDI / USER)** | 24 GDI / 40 USER | **13 GDI / 17 USER** | 16 GDI / 18 USER | **-46% GDI / -58% USER** in Hardware |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | **0.34** / 3.85 ms | 0.45 / **2.19 ms** | Pooled across 5 runs: 5,060 (HW) / 4,804 (SW) frames, 16.66 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **9.47 / 17.57 ms** | 10.26 / 18.30 ms | Both renderers stay well under 20 ms at P99 |

  </div>
</div>

## Headless Frame Benchmark (`just bench`)

`just bench` runs a game without a window on any host platform, renders every tick on the software rasterizer, and reports per-phase latency percentiles (`vm`, `scene_prep`, `render`, `ui`, `frame`) from `EngineHost::phase_times` alongside a Rayon parallel image-decode sweep of `Picture/` and `CharaChip/` (including `.wolf` decryption and decompression). `--warmup N` discards initial ticks before sampling and `--press-every N` presses Confirm once every `N` ticks:

```bash
just bench path/to/Data 600 --press-every 30
RAYON_NUM_THREADS=1 just bench path/to/Data    # single-thread comparison for the picture sweep
```

Measured on the same Ryzen 7 4800H host (WSL2 Linux, 8 Rayon threads vs 1 thread, 600 ticks + 60 warm-up ticks, `--press-every 30`):

| Title | Boot | Max RSS | `vm` P50 / P99 | `render` P50 / P99 | `frame` P50 / P99 | Picture Sweep (8 vs 1 thread) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Rewot.16 (v3.634)** | 133 ms | 317.8 MiB | 0.102 / 10.769 ms | 4.073 / 24.312 ms | 4.562 / 24.771 ms | 591/591 in 640 ms vs 1,552 ms (**2.42×**) |
| **Mad Father Freeware (v2.x)** | 193 ms | 73.8 MiB | 0.078 / 0.238 ms | 2.560 / 3.961 ms | 2.659 / 4.083 ms | 340/340 in 122 ms vs 288 ms (**2.36×**) |
| **Official Sample (v3.691)** | 61 ms | 28.0 MiB | 0.017 / 0.048 ms | 0.140 / 0.578 ms | 0.166 / 0.618 ms | 83/83 in 5 ms vs 5 ms (**1.00×**) |

`scene_prep` and `ui` stayed at or below `0.003 ms` P50 (`≤ 0.064 ms` P99) across all three titles and are recorded in [`benchmark_results.json`](data/benchmark_results.json).

| Phase Row | What It Measures |
| :--- | :--- |
| `vm` | Event VM execution, database reads, movement, collision, and tick-triggered asset loads |
| `scene_prep` | Camera setup, character collection, and scene assembly for the rasterizer |
| `render` | Map layers, depth-sorted characters, panoramas, fog, pictures, flashes, and transitions |
| `ui` | Message, choice, and text-input windows (desktop/web front ends add overlays outside this row) |
| `frame` | One `step` and one `render` measured end-to-end outside the engine |

## Reproducing These Benchmarks on Windows

Run the orchestrator from Windows (or WSL2 with PowerShell interop) against any local game folders containing `Game.exe`:

```bash
python3 tools/benchmark_windows.py \
  --target "Rewot.16 (WOLF v3.634)=path/to/rewot" \
  --target "Mad Father Freeware (WOLF v2.x)=path/to/mad_father_v2" \
  --target "Official Sample (WOLF v3.691)=path/to/sample_game" \
  --iterations 5 --idle-seconds 3 --active-seconds 8 \
  --headless --headless-ticks 600 \
  --output docs/public/data/benchmark_results.json \
  --format markdown
```

---

## Next Steps & Related Documentation

- **Detailed Comparative Tables:** Review per-game idle, active, GPU, and pacing breakdowns in [Comparative Benchmark Summary](explanation/bench_summary.md).

- **Memory & Cache Architecture:** Inspect working-set growth, private commit, VRAM, and cache ceilings in [Memory Architecture & Cache Budgets](explanation/bench_memory.md).

- **Save Pipeline Timings:** Review real `.sav` deserialization distributions and atomic write staging in [Save State Pipeline](explanation/bench_saves.md).

- **Live Telemetry:** Monitor frame times, ticks, and cache pressure in-game with the [Diagnostics HUD & Telemetry](reference/diagnostics_hud.md).
