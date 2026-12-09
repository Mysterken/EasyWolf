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

- **Engine Build:** EasyWolf commit `99005a06abc7`, compiled with `rustc 1.100.0 (0ef1bc386 2026-11-09)` (`--release --locked`, target `x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `6362737402114499`). Default runtime switches (`--tick-source timer`, `--spin-ms 0`, `--gpu-power low`, DirectX 12 first on Windows with `MemoryHints::MemoryUsage`).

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
| **Cold Startup (Median TTI)** | **80.5 ms** | 301.1 ms | 314.3 ms | `Game.exe` opens 3.7–3.9× faster than EasyWolf |
| **Active Gameplay CPU** | **20.7 ± 7.0%** | 25.6 ± 1.9% | 156.3 ± 10.0% | Hardware tracks within 5 pp with tighter variance; Software saturates >1 core |
| **Idle CPU (1 core = 100%)** | **44.0 ± 27.1%** | 47.7 ± 6.9% | 196.7 ± 16.1% | Looping H.264 title video decoded on CPU; Hardware matches `Game.exe` within variance |
| **Idle Working Set (RAM)** | 445.8 ± 17.1 MiB | 433.0 ± 19.1 MiB | **215.1 ± 0.6 MiB** | **-3% WS in Hardware**, **-52% in Software** |
| **Active Working Set (RAM)** | 411.8 ± 16.6 MiB | 429.0 ± 8.2 MiB | **208.9 ± 1.1 MiB** | **-49% WS in Software**; iGPU shared memory adds ~17 MiB in Hardware |
| **Peak Working Set (RAM)** | 479.5 ± 15.2 MiB | 502.3 ± 9.7 MiB | **266.7 ± 3.3 MiB** | **-44% Peak WS in Software**; +5% in Hardware on unified iGPU memory |
| **Active Dedicated VRAM / GPU** | 108.0 MiB (6.9% GPU) | **95.7 MiB** (18.1% GPU) | — *(CPU only)* | **-11% dedicated VRAM** in Hardware via DX12 + `--gpu-power low` |
| **Handles (Active GDI / USER)** | 23 GDI / 40 USER | **13 GDI / 15 USER** | 16 GDI / 16 USER | **-43% GDI / -63% USER** in Hardware; handles stay constant across phases |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.64 / 10.49 ms | **0.54 / 6.85 ms** | Pooled across 5 runs: 3,812 (HW) / 3,870 (SW) frames, 16.67 / 16.64 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **8.89 / 17.33 ms** | 12.03 / 19.42 ms | Sub-9 ms median input response (~0.53 frame) in Hardware mode |

  </div>

  <div id="bench-summary-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **141.5 ms** | 285.1 ms | 284.2 ms | `Game.exe` opens 2.0× faster than EasyWolf |
| **Active Gameplay CPU** | 22.3 ± 3.7% | **15.4 ± 1.3%** | 56.4 ± 4.9% | **-31% CPU in Hardware mode** during active traversal |
| **Idle CPU (1 core = 100%)** | 17.4 ± 6.9% | **16.1 ± 1.9%** | 16.7 ± 1.8% | Both EasyWolf renderers sit below `Game.exe` idle CPU |
| **Idle Working Set (RAM)** | 111.5 ± 2.3 MiB | 173.9 ± 0.6 MiB | **78.4 ± 0.1 MiB** | **-30% Idle WS in Software**; Hardware includes DX12 driver state |
| **Active Working Set (RAM)** | 142.0 ± 3.4 MiB | 245.1 ± 15.3 MiB | **91.9 ± 0.1 MiB** | **-35% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 176.3 ± 4.0 MiB | 250.8 ± 15.2 MiB | **97.5 ± 0.1 MiB** | **-45% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **57.5 MiB** (4.0% GPU) | 101.8 MiB (8.8% GPU) | — *(CPU only)* | Fixed WGPU DX12 iGPU baseline (~95–102 MiB VRAM) |
| **Handles (Active GDI / USER)** | 21 GDI / 20 USER | **13 GDI / 15 USER** | 16 GDI / 16 USER | **-38% GDI / -25% USER** in Hardware; handles stay constant across phases |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.43 / 6.82 ms | **0.53 / 6.73 ms** | Pooled across 5 runs: 3,866 (HW) / 3,863 (SW) frames, 16.66 / 16.68 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **9.95 / 17.38 ms** | 13.14 / 21.62 ms | Sub-10 ms median input-to-present in Hardware mode |

  </div>

  <div id="bench-summary-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median TTI)** | **61.5 ms** | 208.2 ms | 206.4 ms | `Game.exe` opens 3.4× faster than EasyWolf |
| **Active Gameplay CPU** | **15.5 ± 5.0%** | 25.2 ± 2.3% | 41.4 ± 7.4% | `Game.exe` uses less CPU on lightweight scenes; Hardware keeps 0.14 ms median ticks |
| **Idle CPU (1 core = 100%)** | **12.2 ± 6.3%** | 18.2 ± 5.2% | 76.9 ± 12.1% | Scrolling title map keeps CPU higher in Software than Hardware |
| **Idle Working Set (RAM)** | 111.3 ± 17.1 MiB | 187.5 ± 14.1 MiB | **84.7 ± 3.8 MiB** | **-24% Idle WS in Software mode** |
| **Active Working Set (RAM)** | 136.5 ± 16.2 MiB | 212.8 ± 14.3 MiB | **87.4 ± 0.3 MiB** | **-36% Active WS in Software mode** |
| **Peak Working Set (RAM)** | 141.1 ± 17.8 MiB | 219.1 ± 14.2 MiB | **90.4 ± 0.3 MiB** | **-36% Peak WS in Software mode** |
| **Active Dedicated VRAM / GPU** | **37.6 MiB** (4.2% GPU) | 120.9 MiB (8.1% GPU) | — *(CPU only)* | Fixed WGPU DX12 baseline (~121 MiB VRAM) |
| **Handles (Active GDI / USER)** | 24 GDI / 40 USER | **13 GDI / 15 USER** | 16 GDI / 16 USER | **-46% GDI / -63% USER** in Hardware; handles stay constant across phases |
| **Present Jitter (P50 / P99)** | — *(uninstrumented)* | 0.45 / 6.09 ms | **0.46 / 2.48 ms** | Pooled across 5 runs: 3,884 (HW) / 3,872 (SW) frames, 16.65 / 16.66 ms median |
| **Input-to-Present (P50 / P99)** | — *(uninstrumented)* | **10.16** / 19.55 ms | 11.01 / **18.32 ms** | Both renderers stay under 20 ms at P99 |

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
| **Rewot.16 (v3.634)** | 52 ms | 380.7 MiB | 0.095 / 9.954 ms | 4.282 / 19.978 ms | 4.915 / 22.409 ms | 591/591 in 428 ms vs 1,379 ms (**3.22×**) |
| **Mad Father Freeware (v2.x)** | 79 ms | 97.4 MiB | 0.065 / 0.138 ms | 2.488 / 2.818 ms | 2.558 / 2.916 ms | 340/340 in 85 ms vs 255 ms (**3.00×**) |
| **Official Sample (v3.691)** | 34 ms | 29.9 MiB | 0.017 / 0.048 ms | 0.136 / 0.518 ms | 0.161 / 0.559 ms | 83/83 in 2 ms vs 6 ms (**3.00×**) |

`scene_prep` and `ui` stayed at or below `0.004 ms` P50 (`≤ 0.045 ms` P99) across all three titles and are recorded in [`benchmark_results.json`](data/benchmark_results.json).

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
