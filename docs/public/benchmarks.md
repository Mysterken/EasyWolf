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

- **Host GPUs & Displays:** NVIDIA GeForce RTX 3060 Laptop GPU (driver `32.0.15.8157`, 239 Hz) and AMD Radeon Graphics (driver `30.0.13036.2`, 240 Hz).

- **Engine Build:** EasyWolf commit `ee08394876c5`, compiled with `rustc 1.100.0 (0ef1bc386 2026-11-09)` (`--release --locked`, target `x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `7f1ff2e4e16c4b65`). Default pacing switches (`--tick-source timer`, `--spin-ms 0`).

- **Windows Execution Protocol:** `tools/benchmark_windows.py` stages binaries and runtime game files to local Windows NTFS storage (avoiding WSL 9P overhead) with `Start=0` (clean-launch sentinel) and `WindowModeFlag=1` (windowed mode) in the staged `Game.ini`, then invokes `tools/benchmark_runner.ps1` for `N = 5` iterations per engine (`Game.exe`, `wolf-desktop.exe`, and `wolf-desktop.exe --renderer software`). Each iteration measures cold launch to first visible window (TTI), waits 2.5 s to settle (plus waiting past `Game.exe` initialization banners), samples 3.0 s idle, and runs 8.0 s of scripted gameplay via Win32 `SendInput` (`Enter`, `Z`, `X`, and arrow-key walks/menu cycling with verified foreground focus on 5/5 runs).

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
| **Cold Startup (Median TTI)** | **160.7 ms** | 391.7 ms | 397.3 ms | `Game.exe` opens 2.4× faster than EasyWolf |
| **Active Gameplay CPU** | 50.5 ± 3.7% | **39.2 ± 3.4%** | 159.8 ± 10.5% | **-22% CPU in Hardware**; Software compositing saturates >1 core |
| **Idle CPU (1 core = 100%)** | **64.4 ± 13.7%** | 116.3 ± 2.6% | 249.9 ± 17.2% | Multi-layer animated title screen keeps multi-thread CPU elevated until active play |
| **Idle Working Set (RAM)** | 454.2 ± 0.8 MiB | 346.4 ± 0.7 MiB | **224.2 ± 0.7 MiB** | **-24% WS in Hardware**, **-51% in Software** |
| **Active Working Set (RAM)** | 419.7 ± 0.9 MiB | 359.6 ± 1.2 MiB | **230.8 ± 1.7 MiB** | **-14% WS in Hardware**, **-45% in Software** |
| **Peak Working Set (RAM)** | 470.5 ± 0.7 MiB | 437.8 ± 2.1 MiB | **288.8 ± 3.0 MiB** | **-7% Peak WS in Hardware**, **-39% in Software** |
| **Active Dedicated VRAM / GPU** | **76.0 MiB** (1.3% GPU) | 202.1 MiB (2.4% GPU) | — *(CPU only)* | WGPU swapchain and GPU textures add ~126 MiB VRAM on RTX 3060 |
| **Handles (Active GDI / USER)** | 25 GDI / 27 USER | 17 GDI / 27 USER | **16 GDI / 20 USER** | EasyWolf handles stay constant from idle to active play |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.39 / 12.46 ms | **0.64 / 6.83 ms** | Pooled across 5 runs: 4,091 (HW) / 3,838 (SW) frames, 16.66 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **11.04 / 19.59 ms** | 14.64 / 30.93 ms | ~0.66-frame median input response in Hardware mode |

  </div>

  <div id="bench-summary-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **194.7 ms** | 376.8 ms | 445.3 ms | `Game.exe` opens 1.9–2.3× faster than EasyWolf |
| **Active Gameplay CPU** | 45.5 ± 7.5% | **25.9 ± 6.5%** | 63.1 ± 8.0% | **-43% CPU in Hardware mode** during active traversal |
| **Idle CPU (1 core = 100%)** | 42.2 ± 6.1% | **25.7 ± 5.5%** | 25.7 ± 4.0% | **-39% idle CPU** in both EasyWolf renderers (HW 25.65%, SW 25.73%) |
| **Idle Working Set (RAM)** | 102.8 ± 2.9 MiB | 228.6 ± 2.7 MiB | **100.7 ± 0.1 MiB** | Software matches `Game.exe`; Hardware includes discrete GPU driver state |
| **Active Working Set (RAM)** | 128.4 ± 2.7 MiB | 303.4 ± 2.6 MiB | **113.4 ± 0.2 MiB** | **-12% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 160.3 ± 2.6 MiB | 311.2 ± 2.4 MiB | **119.2 ± 0.2 MiB** | **-26% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **48.6 MiB** (1.4% GPU) | 178.6 MiB (2.5% GPU) | — *(CPU only)* | Fixed WGPU discrete-GPU baseline (~179 MiB VRAM) |
| **Handles (Active GDI / USER)** | 22 GDI / 20 USER | 17 GDI / 27 USER | **16 GDI / 20 USER** | EasyWolf handles stay constant from idle to active play |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.36 / 8.51 ms | **0.53 / 6.84 ms** | Pooled across 5 runs: 4,084 (HW) / 3,876 (SW) frames, 16.67 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **9.40 / 18.37 ms** | 13.94 / 24.81 ms | Sub-10 ms median input-to-present in Hardware mode |

  </div>

  <div id="bench-summary-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **142.1 ms** | 361.8 ms | 340.6 ms | `Game.exe` opens 2.4–2.5× faster than EasyWolf |
| **Active Gameplay CPU** | 46.8 ± 1.4% | **32.8 ± 3.0%** | 41.1 ± 4.1% | **-30% CPU in Hardware**, **-12% in Software** |
| **Idle CPU (1 core = 100%)** | 35.7 ± 2.9% | **28.4 ± 3.3%** | 49.5 ± 5.1% | **-21% idle CPU in Hardware** (28.36% vs 35.72%) |
| **Idle Working Set (RAM)** | 117.0 ± 1.2 MiB | 234.2 ± 4.6 MiB | **104.0 ± 0.1 MiB** | **-11% Idle WS in Software mode** |
| **Active Working Set (RAM)** | 143.8 ± 0.5 MiB | 301.2 ± 4.4 MiB | **109.2 ± 0.2 MiB** | **-24% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 147.9 ± 1.2 MiB | 308.0 ± 4.3 MiB | **112.1 ± 0.5 MiB** | **-24% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **40.1 MiB** (1.3% GPU) | 178.9 MiB (2.2% GPU) | — *(CPU only)* | Fixed WGPU discrete-GPU baseline (~179 MiB VRAM) |
| **Handles (Active GDI / USER)** | 24 GDI / 29 USER | 17 GDI / 27 USER | **16 GDI / 20 USER** | EasyWolf handles stay constant from idle to active play |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.36 / 6.66 ms | **0.35 / 2.74 ms** | Pooled across 5 runs: 4,150 (HW) / 3,865 (SW) frames, 16.67 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **10.20 / 34.09 ms** | 11.95 / 18.34 ms | Lower median in Hardware; tighter P99 tail in Software |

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
| **Rewot.16 (v3.634)** | 78 ms | 319.0 MiB | 0.140 / 14.704 ms | 5.371 / 28.415 ms | 5.673 / 37.416 ms | 591/591 in 647 ms vs 1,824 ms (**2.82×**) |
| **Mad Father Freeware (v2.x)** | 135 ms | 100.7 MiB | 0.097 / 0.213 ms | 3.000 / 4.452 ms | 3.105 / 4.618 ms | 340/340 in 118 ms vs 323 ms (**2.74×**) |
| **Official Sample (v3.691)** | 62 ms | 27.1 MiB | 0.053 / 0.155 ms | 0.213 / 0.834 ms | 0.279 / 0.991 ms | 83/83 in 3 ms vs 8 ms (**2.67×**) |

`scene_prep` and `ui` stayed at or below `0.005 ms` P50 (`≤ 0.077 ms` P99) across all three titles and are recorded in [`benchmark_results.json`](data/benchmark_results.json).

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
