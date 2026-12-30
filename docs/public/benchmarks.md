# Empirical Performance Benchmarks

Performance measurements comparing the official WOLF RPG Editor runtime (`Game.exe`) with native EasyWolf (`wolf-desktop.exe`) on Windows 11, together with headless frame timings (`just bench`) and save load and write timings. The numbers are stored in [`docs/public/data/benchmark_results.json`](data/benchmark_results.json).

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

- **Date:** 2026-12-29 for the Windows tables. `Game.exe` and EasyWolf were measured in the same session.

- **Computer:** a desktop PC with Windows 11 Pro (Build 26300), AMD Ryzen 7 5700X (8 cores, 16 threads), 16 GB RAM, Intel Arc B570 (driver `32.0.101.9261`), 2560 × 1440 display at 240 Hz.

- **Build:** EasyWolf commit `661928c226de` (version 0.2.0), `rustc 1.101.0 (4fe83d837 2026-12-22)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `7e58f53988af6308`). Default settings: `--tick-source auto`, `--frame-latency 1`, `--gpu-power low`, DirectX 12.

- **Older figures:** the headless frame benchmark and one save loading table date from 2026-12-14, were taken on another computer and were not measured again. They are marked where they appear. Do not compare them with the figures from this computer.

- **Protocol:** `tools/benchmark_windows.py` copies the binary and the game to a temporary folder, sets windowed mode and a clean start in the copied `Game.ini`, and runs `N = 5` iterations of `Game.exe`, `wolf-desktop.exe` and `wolf-desktop.exe --renderer software`. Each iteration times the launch up to the first visible window, samples 3 s on the title screen, brings the window to the front, and replays a fixed keyboard script while sampling. A window picture is taken after sampling has ended. In all 45 runs the window was in front at the start and at the end, and the picture showed the expected last scene.

## Public Freeware Benchmark Lineup

| Title | Engine Era | Workload Profile |
| :--- | :--- | :--- |
| **Rewot.16** | WOLF RPG v3.634 | Heavyweight modern RPG: 368 MB on disk, 591 image assets (`Picture/` + `CharaChip/`), multi-layer animated UI, large UTF-8 databases |
| **Mad Father (Original Freeware)** | WOLF RPG v2.x | Classic horror-adventure (`ver 2.08` freeware release, not the commercial remake): 41 MB encrypted `Data.wolf` archive, Shift-JIS text, 340 image assets |
| **Official WOLF RPG Sample** | WOLF RPG v3.691 | Lightweight v3.x baseline (`Wolfarl's Sample Game`, installed via `just setup-samples`): 83 image assets, uncompressed `Data/` tree |

## Bare-Metal Windows Summary (Idle & Active Gameplay)

Measurements across `N = 5` iterations. `100%` CPU is one logical core, so values above `100%` mean several cores are busy. Cold startup is the median; the first run of a freshly copied program is often much slower than the other four, and every sample is in [`benchmark_results.json`](data/benchmark_results.json). When these scripts were first used, on 0.1.0, each was replayed at least three times in `Game.exe` and in both EasyWolf renderers with a window picture every half second, and the three showed the same places, menus and lines of text, apart from a few frames of scrolling and fading. During play the graphics card is read once a second through the whole script, for all three: the tables give the mean use and the highest video memory. The title screen figure is one reading.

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

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Change from `Game.exe` |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median)** | 88.1 ms | 152.9 ms | 152.8 ms | Hardware +74%, Software +73% |
| **Active Gameplay CPU** | 27.6 ± 0.9% | 10.7 ± 1.0% | 18.2 ± 0.7% | Hardware -61%, Software -34% |
| **Idle CPU (title screen)** | 46.9 ± 7.1% | 17.8 ± 1.1% | 83.6 ± 2.8% | Hardware -62%, Software +78% |
| **Idle Working Set** | 469.7 ± 0.8 MiB | 262.4 ± 1.3 MiB | 197.7 ± 0.2 MiB | Hardware -44%, Software -58% |
| **Active Working Set** | 404.9 ± 0.5 MiB | 257.8 ± 1.3 MiB | 193.3 ± 0.6 MiB | Hardware -36%, Software -52% |
| **Peak Working Set** | 495.1 ± 0.3 MiB | 277.6 ± 1.4 MiB | 209.8 ± 0.7 MiB | Hardware -44%, Software -58% |
| **Active Private Commit** | 443.0 ± 1.0 MiB | 338.8 ± 1.6 MiB | 183.8 ± 0.7 MiB | Hardware -24%, Software -59% |
| **Dedicated VRAM (peak) / GPU (mean) in play** | 88.9 MiB (2.0% GPU) | 88.2 MiB (1.6% GPU) | — *(CPU only)* | Hardware VRAM -1% |
| **Handles (Active GDI / USER)** | 22 / 29 | 13 / 18 | 16 / 19 | Fewer in both EasyWolf modes |

  </div>

  <div id="bench-summary-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Change from `Game.exe` |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median)** | 152.6 ms | 107.3 ms | 106.8 ms | Hardware -30%, Software -30% |
| **Active Gameplay CPU** | 34.7 ± 1.1% | 12.0 ± 0.5% | 30.1 ± 1.6% | Hardware -66%, Software -13% |
| **Idle CPU (title screen)** | 38.4 ± 4.9% | 17.6 ± 8.4% | 26.1 ± 8.9% | Hardware -54%, Software -32% |
| **Idle Working Set** | 131.2 ± 2.5 MiB | 142.5 ± 0.9 MiB | 89.0 ± 0.2 MiB | Hardware +9%, Software -32% |
| **Active Working Set** | 160.0 ± 2.4 MiB | 179.6 ± 1.5 MiB | 118.4 ± 1.8 MiB | Hardware +12%, Software -26% |
| **Peak Working Set** | 183.6 ± 2.4 MiB | 188.0 ± 1.2 MiB | 120.9 ± 1.8 MiB | Hardware +2%, Software -34% |
| **Active Private Commit** | 174.6 ± 0.5 MiB | 243.6 ± 3.9 MiB | 98.0 ± 0.9 MiB | Hardware +40%, Software -44% |
| **Dedicated VRAM (peak) / GPU (mean) in play** | 80.3 MiB (2.4% GPU) | 71.5 MiB (2.1% GPU) | — *(CPU only)* | Hardware VRAM -11% |
| **Handles (Active GDI / USER)** | 21 / 28 | 13 / 18 | 16 / 19 | Fewer in both EasyWolf modes |

  </div>

  <div id="bench-summary-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Change from `Game.exe` |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median)** | 73.5 ms | 107.0 ms | 107.5 ms | Hardware +46%, Software +46% |
| **Active Gameplay CPU** | 29.4 ± 0.5% | 17.8 ± 0.4% | 16.7 ± 2.1% | Hardware -39%, Software -43% |
| **Idle CPU (title screen)** | 26.4 ± 2.0% | 11.3 ± 2.5% | 19.6 ± 3.4% | Hardware -57%, Software -26% |
| **Idle Working Set** | 123.9 ± 0.4 MiB | 132.1 ± 1.4 MiB | 77.3 ± 0.2 MiB | Hardware +7%, Software -38% |
| **Active Working Set** | 139.9 ± 0.4 MiB | 146.6 ± 2.2 MiB | 83.2 ± 0.1 MiB | Hardware +5%, Software -41% |
| **Peak Working Set** | 142.8 ± 0.7 MiB | 149.5 ± 1.3 MiB | 85.7 ± 0.1 MiB | Hardware +5%, Software -40% |
| **Active Private Commit** | 161.3 ± 1.4 MiB | 184.9 ± 5.0 MiB | 61.0 ± 0.4 MiB | Hardware +15%, Software -62% |
| **Dedicated VRAM (peak) / GPU (mean) in play** | 86.8 MiB (1.2% GPU) | 43.4 MiB (6.6% GPU) | — *(CPU only)* | Hardware VRAM -50% |
| **Handles (Active GDI / USER)** | 24 / 29 | 13 / 18 | 16 / 19 | Fewer in both EasyWolf modes |

  </div>
</div>

## What the Scripts Do

| Script | Start | What is measured |
| :--- | :--- | :--- |
| [`sample.json`](https://github.com/Mysterken/EasyWolf/blob/master/tools/bench_scripts/sample.json) (40 s) | Continue, first save slot | Walks in four directions until a wall stops the hero, opens the menu, reads a dialogue, closes the menu, walks back |
| [`rewot16.json`](https://github.com/Mysterken/EasyWolf/blob/master/tools/bench_scripts/rewot16.json) (24 s) | Continue, second save slot | Steps forward and reads a dialogue with character portraits and full-screen pictures |
| [`madfather.json`](https://github.com/Mysterken/EasyWolf/blob/master/tools/bench_scripts/madfather.json) (34 s) | New Game, then about 145 s of opening that is not sampled | Walks the first room from wall to wall and examines a dresser |

The scripts hold key presses and times only. The saves they start from are not distributed, so use your own save in the same slot.

While something on screen moves, EasyWolf draws extra frames between the 60 game ticks of each second, up to the display's refresh rate. What changes only on a tick, such as a video, is drawn once per tick, and a screen where nothing changes is not presented again. Rewot.16's title screen plays a video at 1024 × 576: the software renderer draws it in full 60 times a second although the video has 30 pictures a second, and its idle CPU there stays above `Game.exe`'s.

## Headless Frame Benchmark (`just bench`)

`just bench` runs a game without a window on any host platform, renders every tick on the software rasterizer, and reports per-phase latency percentiles (`vm`, `scene_prep`, `render`, `ui`, `frame`) from `EngineHost::phase_times` alongside a Rayon parallel image-decode sweep of `Picture/` and `CharaChip/` (including `.wolf` decryption and decompression). `--warmup N` discards initial ticks before sampling and `--press-every N` presses Confirm once every `N` ticks:

```bash
just bench path/to/Data 600 --press-every 30
RAYON_NUM_THREADS=1 just bench path/to/Data    # single-thread comparison for the picture sweep
```

**Older figures, not measured again.** Taken on 2026-12-14 on another computer (AMD Ryzen 7 4800H laptop, WSL2 Linux), at commit `520153bd1052` with `rustc 1.100.0`, with 8 Rayon threads against 1, 600 ticks plus 60 warm-up ticks and `--press-every 30`:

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

Run the tool once per game, from Windows, with a folder that contains `Game.exe`. The script's length goes in `--active-seconds` (`40` for the sample, `24` for Rewot.16, `34` for Mad Father):

```bash
python tools/benchmark_windows.py \
  --target "Official Sample (WOLF v3.691)=path/to/sample_game" \
  --active-script "Official Sample (WOLF v3.691)=tools/bench_scripts/sample.json" \
  --wolf-desktop target/release/wolf-desktop.exe \
  --iterations 5 --idle-seconds 3 --active-seconds 40 \
  --verify-screenshots path/to/pictures \
  --output path/to/results.json --format markdown
```

Replace `--verify-screenshots` with `--alignment path/to/folder` to check that the three programs stay in step. That mode takes a picture every half second, so its numbers are not measurements.

---

## Next Steps & Related Documentation

- **Detailed Comparative Tables:** Review per-game idle, active, GPU, and pacing breakdowns in [Comparative Benchmark Summary](explanation/bench_summary.md).

- **Memory & Cache Architecture:** Inspect working-set growth, private commit, VRAM, and cache ceilings in [Memory Architecture & Cache Budgets](explanation/bench_memory.md).

- **Save Pipeline Timings:** Review `.sav` load and write timings and how a save is written in [Save State Pipeline](explanation/bench_saves.md).

- **Live Telemetry:** Monitor frame times, ticks, and cache pressure in-game with the [Diagnostics HUD & Telemetry](reference/diagnostics_hud.md).
