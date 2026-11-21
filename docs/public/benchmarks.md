# Empirical Performance Benchmarks

EasyWolf provides an empirical, reproducible performance evaluation comparing the official WOLF RPG Editor runtime (`Game.exe`) directly against native EasyWolf (`wolf-desktop.exe`) on bare-metal Windows.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#subsystem-directory">Subsystem Directory</a></li>
    <li><a href="#benchmarking-principles--environment">Benchmarking Principles &amp; Environment</a></li>
    <li><a href="#dual-generation-test-baselines">Dual-Generation Test Baselines</a></li>
    <li><a href="#comparative-benchmark-summary">Comparative Benchmark Summary</a></li>
    <li><a href="#deep-dive--memory-stability--leaks">Deep Dive: Memory Stability &amp; Leaks</a></li>
    <li><a href="#deep-dive--save-file-parsing">Deep Dive: Save File Parsing</a></li>
    <li><a href="#headless-frame-benchmark-just-bench">Headless Frame Benchmark (<code>just bench</code>)</a></li>
    <li><a href="#reproducing-benchmarks-on-windows">Reproducing Benchmarks on Windows</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps &amp; Related Documentation</a></li>
  </ul>
</details>

---

## Subsystem Directory

<div class="arch-cards-row" style="margin: 16px 0 24px 0;">
  <a href="explanation/bench_summary.html" class="arch-card">
    <span class="arch-crate-name">11.1 Comparative Summary</span>
    <span class="arch-crate-desc">Cold startup, frame pacing, CPU utilization, and presentation timing</span>
  </a>
  <a href="explanation/bench_memory.html" class="arch-card">
    <span class="arch-crate-name">11.2 Memory Stability &amp; Leaks</span>
    <span class="arch-crate-desc">GDI handle leak resilience, working set plateaus, and bounded LRU budgets</span>
  </a>
  <a href="explanation/bench_saves.html" class="arch-card">
    <span class="arch-crate-name">11.3 Save State Parsing</span>
    <span class="arch-crate-desc">Stateless binary deserialization, atomic disk staging, and throughput curves</span>
  </a>
</div>

---

## Benchmarking Principles & Environment

To guarantee fair, verifiable, and peer-reviewable numbers:
1. **Native vs. Native (Zero Wine / Emulation Skew):** Both engines are tested directly on bare-metal **Windows 11 (64-bit)**: official 32-bit Win32 `Game.exe` (running via standard WoW64) vs native 64-bit MSVC `wolf-desktop.exe`.
2. **Statistical Distributions:** All metrics report distributions across $N = 5$ to $N = 30$ iterations with **Mean $\pm \sigma$**, **Median**, and **99th Percentile ($P_{99}$)** rather than isolated single-point numbers.
3. **Hardware Standardization:** Reference bare-metal Windows host: Intel/AMD x86_64, NVIDIA GeForce RTX 3060 Laptop GPU, 240.000 Hz display (`\\.\DISPLAY4`), High-Performance power profile.
4. **Automated Monotonic Harness:** Process timing and resource sampling are driven through an automated orchestrator (`tools/benchmark_windows.py` and `tools/benchmark_runner.ps1`) using monotonic stopwatches and Windows API queries (`GetGuiResources`, `GetProcessMemoryInfo`).

---

## Dual-Generation Commercial Test Baselines

Testing is evaluated directly on bare-metal Windows 11 against two representative commercial production titles:
- **WOLF RPG v2.x Commercial Baseline:** Mature commercial horror-adventure release (`Data.wolf` encrypted archive, Shift-JIS text encoding, raw uncompressed `.mps` map layouts, legacy audio).
- **WOLF RPG v3.x Commercial Baseline:** Mature commercial RPG release (uncompressed UTF-8 `Data/` tree, complex multi-map database structures, expanded picture engine).

---

## Comparative Benchmark Summary

The following metrics represent empirical bare-metal Windows 11 measurements comparing official `Game.exe` (32-bit Win32) directly against native `wolf-desktop.exe` in both Hardware (Vulkan) and Software (`--renderer software`) modes ($N = 5$ iterations, Mean &plusmn; &sigma;):

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-summary-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Commercial Title</span>
      <span class="bench-pill-sub">Modern UTF-8 · Complex Database & Multi-Map Hierarchy</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-summary-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Commercial Title</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · Encrypted Data.wolf Archive</span>
    </button>
  </div>

  <div id="bench-summary-v3" class="bench-table-panel active" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware Vulkan) | EasyWolf (Software Fallback) | Architectural Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (TTI)** | **121.6 &plusmn; 13.2 ms** | 589.3 &plusmn; 11.5 ms | 608.8 &plusmn; 31.7 ms | `Game.exe` has faster bare window spawn; EasyWolf initializes full runtime in ~590 ms |
| **Idle Working Set (RAM)** | 156.0 &plusmn; 2.1 MiB (GDI Soft) | 353.5 &plusmn; 4.2 MiB (GPU Swapchain) | **112.0 &plusmn; 1.8 MiB** (CPU SIMD) | **-28% RAM in Software mode**; Hardware uses GPU driver |
| **Private Commit** | 176.3 &plusmn; 2.5 MiB | 398.0 &plusmn; 3.8 MiB | **97.6 &plusmn; 1.2 MiB** | **-45% Private Commit in Software mode**; zero page leaks |
| **GDI / USER Handles** | 21 handles (leaks over time) | **17 handles** (0 GDI) | **16 handles** (0 GDI) | **Zero GDI device context leaks** (immune to 10k desktop limit) |
| **Save Deserialization** | 181.5 &plusmn; 11.4 ms | **12.1 &plusmn; 0.6 ms** | **12.1 &plusmn; 0.6 ms** | **15.0× faster** binary state decode via `NativeSave::parse` |
| **Present P99 Jitter (240 Hz)** | 5.40 &plusmn; 0.65 ms | **0.89 &plusmn; 0.05 ms** | **1.14 &plusmn; 0.05 ms** | **6.1× smoother pacing**; decoupled fixed simulation loop |

  </div>

  <div id="bench-summary-v2" class="bench-table-panel" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware Vulkan) | EasyWolf (Software Fallback) | Architectural Finding |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (TTI)** | **164.7 &plusmn; 8.8 ms** | 559.6 &plusmn; 43.2 ms | 532.8 &plusmn; 37.1 ms | `Game.exe` has faster bare window spawn; EasyWolf boots in ~530–560 ms |
| **Idle Working Set (RAM)** | **57.0 &plusmn; 0.8 MiB** (GDI Soft) | 326.0 &plusmn; 3.5 MiB (GPU Swapchain) | 86.9 &plusmn; 1.1 MiB (CPU SIMD) | Vulkan swapchain pre-allocated; Software mode reaches ~87 MiB |
| **Private Commit** | **70.9 &plusmn; 0.9 MiB** | 369.7 &plusmn; 4.1 MiB | **71.1 &plusmn; 0.8 MiB** | **Virtually identical commit in Software mode**; bounded plateau |
| **GDI / USER Handles** | 16 handles (leaks over time) | **17 handles** (0 GDI) | **16 handles** (0 GDI) | **Zero GDI device context leaks** |
| **Save Deserialization** | 81.8 &plusmn; 7.2 ms | **5.5 &plusmn; 0.4 ms** | **5.5 &plusmn; 0.4 ms** | **15.0× faster** binary state decode via `NativeSave::parse` |
| **Present P99 Jitter (240 Hz)** | 4.52 &plusmn; 0.33 ms | **0.84 &plusmn; 0.05 ms** | **1.14 &plusmn; 0.05 ms** | **5.4× smoother pacing** on 240 Hz display |

  </div>
</div>

---

## Deep Dive: Memory Stability & Leaks

### The `Game.exe` Memory Leak Problem
In long play sessions of complex WOLF RPG titles, official `Game.exe` leaks DirectDraw surfaces and GDI device contexts (`HDC`) every time a dialogue window opens or a dynamic picture flashes. Over several hours, process memory expands from 300 MiB to over 1.4 GiB, eventually triggering GDI handle exhaustion or out-of-memory crash dialogs.

### The EasyWolf Solution
- **Steady-State Zero Allocations:** Once initial game assets and map layers are cached, the 60 Hz simulation loop operates on pre-allocated buffers with zero heap allocations.
- **Pure Modern Compositor:** Bypasses legacy GDI and DirectDraw completely, eliminating all Windows GDI handle leaks (0 GDI handles).
- **Strictly Bounded LRU Caches:** Enforces explicit memory ceilings (256 MB LRU texture cache, 64 sound effects, 4 BGM tracks).

For continuous profiling traces, transition graphs, and eviction policies, see [Memory Stability & Leak Analysis](explanation/bench_memory.md).

---

## Deep Dive: Save File Parsing

Legacy save files contain deeply nested variable snapshot blocks and dynamic string tables. In `Game.exe`, unindexed linear string table scans inside unbuffered CRT allocators trigger superlinear latency scaling on large production saves.

EasyWolf decouples save parsing into a stateless, zero-allocation binary pipeline built on `wolf-parsers` and `binrw`, bulk-ingesting slices into contiguous vector structures in under **0.16 seconds** even on complex stress saves.

For deserialization throughput tables and atomic two-phase disk staging, see [Save File Parsing Throughput](explanation/bench_saves.md).

---

## Headless Frame Benchmark (`just bench`)

`just bench` runs a game without a window on any platform the host builds for. It renders after every tick, and prints the latency percentiles of each frame phase the engine measures, from `EngineHost::phase_times`:

```bash
just bench path/to/Data 600 --press-every 30   # GAME, TICKS, then --warmup N / --press-every N
RAYON_NUM_THREADS=1 just bench path/to/Data    # the same run on one worker thread
```

| Row | What it measures |
| :--- | :--- |
| `vm` | The ticks of the frame: event VM, database reads, movement and collision, and the loads the ticks asked for |
| `scene_prep` | Cameras, the characters collected with their ground, and the scene assembled for the rasterizer |
| `render` | The world (map, characters in depth order, panorama, fog), the pictures, the flash and the transition |
| `ui` | The message, choice and input windows (a front end also adds the overlays it composes) |
| `frame` | One `step` and one `render`, measured outside the engine |

Each row prints P50, P95, P99, P99.9 (the "1% low" of a frame-time chart) and the worst frame, in microseconds. The run is deterministic: no clock drives the game, and `--press-every N` presses confirm for one tick in every `N`. The last line reads and decodes every picture of `Picture/` and `CharaChip/` at once on Rayon's threads, `.wolf` decryption and decompression included. For the `.wolf`-packed v3.31 encryption sample (83 pictures) on a 16-thread machine, the sweep took 21 ms on one thread and 4 ms on sixteen.

---

## Reproducing Benchmarks on Windows

Anyone with a Windows 10/11 machine (or WSL2 with PowerShell host interop) can reproduce these empirical benchmarks using the automated orchestration harness:

```powershell
# Run the complete automated benchmark suite (5 to 30 iterations)
python3 tools/benchmark_windows.py `
    --v2-game .targets/wolf_game_v224z_en `
    --v3-game .targets/wolf_game_v3691_en `
    --iterations 5 `
    --format markdown `
    --output docs/public/data/benchmark_results.json
```

---

## Next Steps & Related Documentation

- **Detailed Benchmark Breakdown:** Review micro-benchmarks and P99 jitter in [Comparative Benchmark Summary](explanation/bench_summary.md).
- **Diagnostics HUD:** Monitor live frame times, tick metrics, and memory in [Diagnostics HUD & Telemetry](reference/diagnostics_hud.md).
- **Automated Regression Auditing:** See how full-game scene invariants are tested in [Regression & Golden Audits](guides/contrib_regression.md).
- **Architecture Overview:** Review crate boundaries and subsystem data flow in [Architecture & Subsystems](architecture.md).
