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

- **Date:** 2026-12-25 for the Windows tables.

- **Computer:** a desktop PC with Windows 11 Pro (Build 26300), AMD Ryzen 7 5700X (8 cores, 16 threads), 16 GB RAM, Intel Arc B570 (driver `32.0.101.9261`), 2560 × 1440 display at 240 Hz.

- **Build:** EasyWolf commit `0e481fd97f88`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, `--release --locked` (`x86_64-pc-windows-msvc`, `wolf-desktop.exe` SHA-256 prefix `791ed78b0a98ab14`). Default settings: `--tick-source auto`, `--frame-latency 1`, `--gpu-power low`, DirectX 12. The `Game.exe` runs were taken earlier the same day, on the same computer with the same scripts.

- **Older figures:** the headless frame benchmark and one save loading table date from 2026-12-14, were taken on another computer and were not measured again. They are marked where they appear. Do not compare them with the figures from this computer.

- **Protocol:** `tools/benchmark_windows.py` copies the binary and the game to a temporary folder, sets windowed mode and a clean start in the copied `Game.ini`, and runs `N = 5` iterations of `Game.exe`, `wolf-desktop.exe` and `wolf-desktop.exe --renderer software`. Each iteration times the launch up to the first visible window, samples 3 s on the title screen, brings the window to the front, and replays a fixed keyboard script while sampling. A window picture is taken after sampling has ended. In all 45 runs the window was in front at the start and at the end, and the picture showed the expected last scene.

## Public Freeware Benchmark Lineup

| Title | Engine Era | Workload Profile |
| :--- | :--- | :--- |
| **Rewot.16** | WOLF RPG v3.634 | Heavyweight modern RPG: 368 MB on disk, 591 image assets (`Picture/` + `CharaChip/`), multi-layer animated UI, large UTF-8 databases |
| **Mad Father (Original Freeware)** | WOLF RPG v2.x | Classic horror-adventure (`ver 2.08` freeware release, not the commercial remake): 41 MB encrypted `Data.wolf` archive, Shift-JIS text, 340 image assets |
| **Official WOLF RPG Sample** | WOLF RPG v3.691 | Lightweight v3.x baseline (`Wolfarl's Sample Game`, installed via `just setup-samples`): 83 image assets, uncompressed `Data/` tree |

## Bare-Metal Windows Summary (Idle & Active Gameplay)

Measurements across `N = 5` iterations. `100%` CPU is one logical core, so values above `100%` mean several cores are busy. Cold startup is the median; the first run of a freshly copied program is often much slower than the other four, and every sample is in [`benchmark_results.json`](data/benchmark_results.json). Before measuring, each script was replayed at least three times in `Game.exe` and in both EasyWolf renderers with a window picture every half second, and the three showed the same places, menus and lines of text, apart from a few frames of scrolling and fading. The graphics card and video memory figures marked "after the script" are one reading taken right after the scripted input ends, on a still screen, for both players, not a sample of play.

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
| **Cold Startup (Median)** | 86.4 ms | 197.7 ms | 186.0 ms | Hardware +129%, Software +115% |
| **Active Gameplay CPU** | 28.1 ± 1.1% | 13.2 ± 1.1% | 17.8 ± 0.4% | Hardware -53%, Software -37% |
| **Idle CPU (title screen)** | 45.8 ± 7.3% | 16.5 ± 0.9% | 87.8 ± 3.0% | Hardware -64%, Software +92% |
| **Idle Working Set** | 469.7 ± 0.9 MiB | 268.4 ± 5.3 MiB | 195.6 ± 0.5 MiB | Hardware -43%, Software -58% |
| **Active Working Set** | 404.6 ± 0.5 MiB | 261.8 ± 5.9 MiB | 190.6 ± 0.5 MiB | Hardware -35%, Software -53% |
| **Peak Working Set** | 494.8 ± 0.5 MiB | 287.4 ± 5.0 MiB | 207.1 ± 0.6 MiB | Hardware -42%, Software -58% |
| **Active Private Commit** | 442.6 ± 1.5 MiB | 463.9 ± 1.8 MiB | 181.0 ± 0.8 MiB | Hardware +5%, Software -59% |
| **Dedicated VRAM / GPU after the script** | 75.7 MiB (2.0% GPU) | 204.7 MiB (6.4% GPU) | — *(CPU only)* | Hardware VRAM +171% |
| **Handles (Active GDI / USER)** | 22 / 26 | 13 / 19 | 16 / 19 | Fewer in both EasyWolf modes |

  </div>

  <div id="bench-summary-madfather" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Change from `Game.exe` |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median)** | 152.5 ms | 121.8 ms | 121.3 ms | Hardware -20%, Software -20% |
| **Active Gameplay CPU** | 35.7 ± 1.0% | 17.7 ± 1.1% | 30.9 ± 0.5% | Hardware -50%, Software -13% |
| **Idle CPU (title screen)** | 46.3 ± 13.2% | 17.5 ± 8.1% | 23.2 ± 4.3% | Hardware -62%, Software -50% |
| **Idle Working Set** | 131.1 ± 2.5 MiB | 143.7 ± 5.4 MiB | 87.7 ± 0.2 MiB | Hardware +10%, Software -33% |
| **Active Working Set** | 159.7 ± 2.5 MiB | 238.7 ± 4.8 MiB | 163.8 ± 0.4 MiB | Hardware +50%, Software +3% |
| **Peak Working Set** | 187.0 ± 6.8 MiB | 243.0 ± 5.2 MiB | 179.2 ± 0.2 MiB | Hardware +30%, Software -4% |
| **Active Private Commit** | 173.7 ± 0.6 MiB | 423.5 ± 1.6 MiB | 143.0 ± 0.5 MiB | Hardware +144%, Software -18% |
| **Dedicated VRAM / GPU after the script** | 76.0 MiB (2.4% GPU) | 194.1 MiB (5.0% GPU) | — *(CPU only)* | Hardware VRAM +155% |
| **Handles (Active GDI / USER)** | 21 / 26 | 13 / 19 | 16 / 19 | Fewer in both EasyWolf modes |

  </div>

  <div id="bench-summary-sample" class="bench-table-panel" role="tabpanel">

| Metric | Official `Game.exe` (Win32) | EasyWolf Hardware (WGPU) | EasyWolf Software (`--renderer software`) | Change from `Game.exe` |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (Median)** | 71.9 ms | 107.0 ms | 107.4 ms | Hardware +49%, Software +49% |
| **Active Gameplay CPU** | 28.4 ± 0.5% | 19.3 ± 0.6% | 14.3 ± 2.5% | Hardware -32%, Software -50% |
| **Idle CPU (title screen)** | 24.7 ± 1.7% | 17.3 ± 9.4% | 21.1 ± 3.9% | Hardware -30%, Software -15% |
| **Idle Working Set** | 123.7 ± 0.3 MiB | 133.9 ± 5.9 MiB | 75.8 ± 0.1 MiB | Hardware +8%, Software -39% |
| **Active Working Set** | 138.2 ± 3.6 MiB | 148.3 ± 5.7 MiB | 81.8 ± 0.5 MiB | Hardware +7%, Software -41% |
| **Peak Working Set** | 142.5 ± 0.3 MiB | 161.2 ± 6.5 MiB | 84.2 ± 0.6 MiB | Hardware +13%, Software -41% |
| **Active Private Commit** | 162.1 ± 0.6 MiB | 271.3 ± 2.1 MiB | 60.1 ± 0.8 MiB | Hardware +67%, Software -63% |
| **Dedicated VRAM / GPU after the script** | 86.8 MiB (1.2% GPU) | 131.5 MiB (13.9% GPU) | — *(CPU only)* | Hardware VRAM +51% |
| **Handles (Active GDI / USER)** | 24 / 26 | 13 / 21 | 16 / 19 | Fewer in both EasyWolf modes |

  </div>
</div>

## What the Scripts Do

| Script | Start | What is measured |
| :--- | :--- | :--- |
| [`sample.json`](https://github.com/Mysterken/EasyWolf/blob/master/tools/bench_scripts/sample.json) (40 s) | Continue, first save slot | Walks in four directions until a wall stops the hero, opens the menu, reads a dialogue, closes the menu, walks back |
| [`rewot16.json`](https://github.com/Mysterken/EasyWolf/blob/master/tools/bench_scripts/rewot16.json) (24 s) | Continue, second save slot | Steps forward and reads a dialogue with character portraits and full-screen pictures |
| [`madfather.json`](https://github.com/Mysterken/EasyWolf/blob/master/tools/bench_scripts/madfather.json) (34 s) | New Game, then about 145 s of opening that is not sampled | Walks the first room from wall to wall and examines a dresser |

The scripts hold key presses and times only. The saves they start from are not distributed, so use your own save in the same slot.

While something on screen moves, EasyWolf draws extra frames between the 60 game ticks of each second, up to the display's refresh rate. What changes only on a tick, such as a video, is drawn once per tick. Rewot.16's title screen plays a video at 1024 × 576: the software renderer draws it in full 60 times a second although the video has 30 pictures a second, and its idle CPU there stays above `Game.exe`'s.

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
