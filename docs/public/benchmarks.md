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

- **Engine Build:** EasyWolf commit `303ec564ac50`, compiled with `rustc 1.100.0 (0ef1bc386 2026-11-09)` (`--release --locked`, target `x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `91e280a92cfa3aa8`). Default runtime switches (`--tick-source timer`, `--spin-ms 0`, `--gpu-power low`, DirectX 12 first on Windows with `MemoryHints::MemoryUsage`).

- **Windows Execution Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files to local Windows NTFS storage (avoiding WSL 9P overhead) with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini`, then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine (`Game.exe`, `wolf-desktop.exe`, and `wolf-desktop.exe --renderer software`). Each iteration measures cold launch to first visible window (TTI), waits 2.5 s to settle (plus waiting past `Game.exe` initialization banners), samples 3.0 s idle, executes a Continue/slot-select prelude into a saved gameplay scene, and replays 8.0 s of scripted gameplay input via Win32 `SendInput` (replayed from recorded `.ewbug.zip` gameplay recordings with verified foreground focus on 5/5 runs).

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
| **Cold Startup (Median TTI)** | **110.8 ms** | 295.2 ms | 260.8 ms | `Game.exe` opens 2.4–2.7× faster than EasyWolf |
| **Active Gameplay CPU** | 71.1 ± 3.1% | **43.8 ± 2.0%** | 190.8 ± 5.2% | **-38% active CPU in Hardware mode** with tighter variance |
| **Idle CPU (1 core = 100%)** | 81.4 ± 8.4% | **34.7 ± 1.4%** | 175.7 ± 16.4% | **-57% idle CPU in Hardware** (planar GPU YUV420 title video decode) |
| **Idle Working Set (RAM)** | 452.6 ± 17.1 MiB | 313.0 ± 6.7 MiB | **183.6 ± 0.7 MiB** | **-31% WS in Hardware**, **-59% in Software** |
| **Active Working Set (RAM)** | 483.5 ± 17.1 MiB | 369.5 ± 8.1 MiB | **187.4 ± 0.3 MiB** | **-24% WS in Hardware**, **-61% in Software** |
| **Peak Working Set (RAM)** | 484.7 ± 16.9 MiB | 380.3 ± 6.7 MiB | **188.7 ± 0.2 MiB** | **-22% Peak WS in Hardware**, **-61% in Software** |
| **Active Dedicated VRAM / GPU** | **86.7 MiB** (13.7% GPU) | 127.6 MiB (25.0% GPU) | — *(CPU only)* | GPU handles H.264 YUV conversion + 15+ active picture layers |
| **Handles (Active GDI / USER)** | 27 GDI / 39 USER | **13 GDI / 17 USER** | 16 GDI / 18 USER | **-52% GDI / -56% USER** in Hardware |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | **0.55 / 3.85 ms** | 0.76 / 4.13 ms | Pooled across 5 runs: 3,939 (HW) / 4,959 (SW) frames, 16.66 / 16.65 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **10.36 / 19.00 ms** | 16.20 / 33.95 ms | Sub-19 ms P99 input response in Hardware mode |

  </div>

  <div id="bench-summary-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **153.7 ms** | 235.5 ms | 220.6 ms | `Game.exe` opens 1.4–1.5× faster than EasyWolf |
| **Active Gameplay CPU** | 46.3 ± 0.8% | **16.5 ± 0.7%** | 17.9 ± 1.2% | **-64% CPU in Hardware**, **-61% CPU in Software** during Map 47 gameplay |
| **Idle CPU (1 core = 100%)** | 45.9 ± 9.0% | **16.4 ± 0.9%** | 17.9 ± 3.0% | **-64% idle CPU in Hardware**, **-61% in Software** |
| **Idle Working Set (RAM)** | 113.6 ± 2.0 MiB | 163.8 ± 0.7 MiB | **60.4 ± 0.1 MiB** | **-47% Idle WS in Software**; Hardware includes DX12 driver state |
| **Active Working Set (RAM)** | 112.3 ± 2.3 MiB | 159.3 ± 0.7 MiB | **61.0 ± 0.1 MiB** | **-46% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 132.0 ± 2.2 MiB | 166.3 ± 1.7 MiB | **63.7 ± 0.2 MiB** | **-52% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **29.5 MiB** (4.7% GPU) | 111.2 MiB (12.1% GPU) | — *(CPU only)* | Fixed WGPU DX12 iGPU baseline (~111–128 MiB VRAM) |
| **Handles (Active GDI / USER)** | 18 GDI / 20 USER | **13 GDI / 17 USER** | 16 GDI / 18 USER | **-28% GDI / -15% USER** in Hardware; flat across idle/active |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.43 / 2.32 ms | **0.43 / 2.27 ms** | Pooled across 5 runs: 4,910 (HW) / 4,698 (SW) frames, 16.66 / 16.67 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **9.26** / 19.03 ms | 10.08 / **18.88 ms** | Sub-10 ms median / ~19 ms P99 input response |

  </div>

  <div id="bench-summary-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **95.7 ms** | 179.3 ms | 156.7 ms | `Game.exe` opens 1.6–1.9× faster than EasyWolf |
| **Active Gameplay CPU** | 41.0 ± 1.7% | **19.2 ± 1.1%** | 26.9 ± 1.1% | **-53% CPU in Hardware**, **-34% CPU in Software** during Map 3 gameplay |
| **Idle CPU (1 core = 100%)** | 33.9 ± 2.4% | **13.2 ± 1.4%** | 26.7 ± 1.8% | **-61% idle CPU in Hardware**, **-21% in Software** |
| **Idle Working Set (RAM)** | 111.8 ± 16.5 MiB | 166.3 ± 0.4 MiB | **61.1 ± 0.5 MiB** | **-45% Idle WS in Software mode** |
| **Active Working Set (RAM)** | 142.4 ± 16.4 MiB | 180.5 ± 1.0 MiB | **64.0 ± 0.4 MiB** | **-55% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 142.8 ± 16.4 MiB | 182.9 ± 1.0 MiB | **65.6 ± 0.3 MiB** | **-54% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **35.1 MiB** (5.0% GPU) | 127.3 MiB (9.8% GPU) | — *(CPU only)* | Fixed WGPU DX12 baseline (~127 MiB VRAM) |
| **Handles (Active GDI / USER)** | 24 GDI / 40 USER | **13 GDI / 17 USER** | 16 GDI / 18 USER | **-46% GDI / -57% USER** in Hardware; flat across idle/active |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.47 / 5.14 ms | **0.46 / 2.73 ms** | Pooled across 5 runs: 4,748 (HW) / 4,570 (SW) frames, 16.68 / 16.66 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **10.95 / 17.16 ms** | 12.13 / 19.29 ms | Both renderers stay under 20 ms at P99 |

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
| **Rewot.16 (v3.634)** | 81 ms | 329.6 MiB | 0.148 / 11.077 ms | 5.416 / 26.897 ms | 5.716 / 29.129 ms | 591/591 in 786 ms vs 1,798 ms (**2.29×**) |
| **Mad Father Freeware (v2.x)** | 144 ms | 74.3 MiB | 0.090 / 0.274 ms | 2.743 / 4.148 ms | 2.851 / 4.298 ms | 340/340 in 124 ms vs 268 ms (**2.16×**) |
| **Official Sample (v3.691)** | 169 ms | 28.1 MiB | 0.019 / 0.099 ms | 0.143 / 0.551 ms | 0.172 / 0.656 ms | 83/83 in 4 ms vs 5 ms (**1.25×**) |

`scene_prep` and `ui` stayed at or below `0.005 ms` P50 (`≤ 0.081 ms` P99) across all three titles and are recorded in [`benchmark_results.json`](data/benchmark_results.json).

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
