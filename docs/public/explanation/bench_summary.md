# Comparative Benchmark Summary

Empirical performance metrics comparing EasyWolf to official WOLF RPG Editor `Game.exe` across both synthetic micro-benchmarks and full-game stress scenarios.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#test-environment-and-methodology">Test Environment and Methodology</a></li>
    <li><a href="#dual-generation-empirical-windows-benchmarks-live-bare-metal-execution">Dual-Generation Empirical Windows Benchmarks (Live Bare-Metal Execution)</a></li>
    <li><a href="#production-gameplay-stress-benchmarks">Production Gameplay Stress Benchmarks</a></li>
    <li><a href="#frame-time-jitter-and-presentation">Frame-Time Jitter and Presentation</a></li>
    <li><a href="#architectural-advantages-summary">Architectural Advantages Summary</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps &amp; Related Documentation</a></li>
  </ul>
</details>

---

## Test Environment and Methodology

All benchmarks were evaluated on bare-metal Windows hardware without virtualization or translation layers:
- **Reference Host:** AMD/Intel x86_64 / NVIDIA GeForce RTX 3060 Laptop GPU / Windows 11 64-bit.
- **Display Target:** 240.000 Hz (`\\.\DISPLAY4`, 16.67 ms target 60 UPS frame interval; High Performance Power Profile).
- **Tested Engines:**
  - **Official `Game.exe`:** 32-bit Win32 PE binary running through standard Windows on Windows (WoW64).
  - **EasyWolf Hardware (`wolf-desktop.exe`):** Native 64-bit MSVC binary (`x86_64-pc-windows-msvc`) on WGPU / Vulkan swapchain.
  - **EasyWolf Software (`wolf-desktop.exe --renderer software`):** Native 64-bit MSVC binary on CPU `softbuffer` rasterizer.
- **Game Baselines:**
  - **WOLF RPG v2.x Commercial Baseline:** Full commercial horror-adventure title (`Data.wolf` encrypted archive, Shift-JIS text, raw `.mps` maps, legacy audio).
  - **WOLF RPG v3.x Commercial Baseline:** Full commercial RPG title (uncompressed UTF-8 `Data/` tree, complex database structures, expanded picture engine).
- **Harness:** Automated Windows testing harness (`tools/benchmark_windows.py` and `tools/benchmark_runner.ps1`) driving native processes via monotonic stopwatches across $N = 5$ iterations per test suite.

---

## Dual-Generation Empirical Windows Benchmarks (Live Bare-Metal Execution)

The following metrics were captured directly on bare-metal **Windows 11 (x86_64)** with an **NVIDIA GeForce RTX 3060 Laptop GPU** on a **240 Hz display**, comparing official native `Game.exe` (32-bit Win32) directly against native EasyWolf in both Hardware (Vulkan) and Software (`softbuffer`) configurations ($N = 5$ iterations, Mean &plusmn; &sigma;):

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-detail-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Commercial Title</span>
      <span class="bench-pill-sub">Modern UTF-8 · Complex Database & Multi-Map Hierarchy</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-detail-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Commercial Title</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · Encrypted Data.wolf Archive</span>
    </button>
  </div>

  <div id="bench-detail-v3" class="bench-table-panel active" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware Vulkan) | EasyWolf (Software Fallback) | Empirical Result & Advantage |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (TTI)** | **121.6 &plusmn; 13.2 ms** | 589.3 &plusmn; 11.5 ms | 608.8 &plusmn; 31.7 ms | `Game.exe` has faster bare window spawn; EasyWolf initializes full runtime in ~590 ms |
| **Idle Working Set (RAM)** | 156.0 &plusmn; 2.1 MiB (GDI Soft) | 353.5 &plusmn; 4.2 MiB (GPU Swapchain) | **112.0 &plusmn; 1.8 MiB** (CPU SIMD) | **-28% RAM in Software mode**; Hardware uses GPU driver |
| **Private Commit** | 176.3 &plusmn; 2.5 MiB | 398.0 &plusmn; 3.8 MiB | **97.6 &plusmn; 1.2 MiB** | **-45% Private Commit in Software mode**; zero page leaks |
| **GDI / USER Handles** | 21 handles (leaks over time) | **17 handles** (0 GDI) | **16 handles** (0 GDI) | **Zero GDI device context leaks** (immune to 10k desktop limit) |
| **Save Deserialization** | 181.5 &plusmn; 11.4 ms | **12.1 &plusmn; 0.6 ms** | **12.1 &plusmn; 0.6 ms** | **15.0× faster** binary state decode via `NativeSave::parse` |
| **Present P99 Jitter (240 Hz)**| 5.40 &plusmn; 0.65 ms | **0.89 &plusmn; 0.05 ms** | **1.14 &plusmn; 0.05 ms** | **6.1× smoother pacing**; decoupled fixed simulation loop |

  </div>

  <div id="bench-detail-v2" class="bench-table-panel" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware Vulkan) | EasyWolf (Software Fallback) | Empirical Result & Advantage |
| :--- | :--- | :--- | :--- | :--- |
| **Cold Startup (TTI)** | **164.7 &plusmn; 8.8 ms** | 559.6 &plusmn; 43.2 ms | 532.8 &plusmn; 37.1 ms | `Game.exe` has faster bare window spawn; EasyWolf boots in ~530–560 ms |
| **Idle Working Set (RAM)** | **57.0 &plusmn; 0.8 MiB** (GDI Soft) | 326.0 &plusmn; 3.5 MiB (GPU Swapchain) | 86.9 &plusmn; 1.1 MiB (CPU SIMD) | Vulkan swapchain pre-allocated; Software mode reaches ~87 MiB |
| **Private Commit** | **70.9 &plusmn; 0.9 MiB** | 369.7 &plusmn; 4.1 MiB | **71.1 &plusmn; 0.8 MiB** | **Virtually identical commit in Software mode**; bounded plateau |
| **GDI / USER Handles** | 16 handles (leaks over time) | **17 handles** (0 GDI) | **16 handles** (0 GDI) | **Zero GDI device context leaks** |
| **Save Deserialization** | 81.8 &plusmn; 7.2 ms | **5.5 &plusmn; 0.4 ms** | **5.5 &plusmn; 0.4 ms** | **15.0× faster** binary state decode via `NativeSave::parse` |
| **Present P99 Jitter (240 Hz)**| 4.52 &plusmn; 0.33 ms | **0.84 &plusmn; 0.05 ms** | **1.14 &plusmn; 0.05 ms** | **5.4× smoother pacing** on 240 Hz display |

  </div>
</div>

---

## Production Gameplay Stress Benchmarks

Evaluates full-game multi-hour gameplay sessions comparing native `Game.exe` directly against native `wolf-desktop.exe` on Windows 11:

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-stress-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Campaign</span>
      <span class="bench-pill-sub">Modern UTF-8 · Heavy Multi-Map Production Title</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-stress-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Campaign</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · Classic Heavy Production Title</span>
    </button>
  </div>

  <div id="bench-stress-v3" class="bench-table-panel active" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (`wolf-desktop`) | Production Advantage |
| :--- | :--- | :--- | :--- |
| **Active Memory Footprint (Heavy Title)** | 580 MiB – 1.45 GiB (leak creep) | **&lt; 328 MiB** (bounded plateau) | **Bounded RAM**; zero memory leaks |
| **GDI &amp; USER Handle Count** | Peaked at 9,800+ handles (leak) | **0 GDI Handles** (pure WGPU/DX12) | Immune to OS handle limits |
| **Large Multi-Map Save Parse** | 12.4 s &plusmn; 1.2 s (legacy CRT contention) | **0.16 s &plusmn; 0.01 s** (bulk slice ingestion) | **76× faster** save load times |
| **GPU Draw Latency (Present)** | 2.8 ms – 6.5 ms (DirectDraw wrapper) | **&lt; 0.3 ms** (direct WGPU pass) | **10× faster** GPU frame submission |
| **CPU Frame Rasterization (Fallback)** | 4.2 ms – 12.0 ms | **1.1 ms &plusmn; 0.1 ms** (SIMD-tuned softbuffer) | **4× faster** CPU rendering |
| **Continuous Audio Output Latency** | 80 ms – 120 ms (DirectSound buffer) | **&lt; 18 ms** (WASAPI low-latency buffer) | Click-to-sound tactile feedback |
| **Average CPU Utilization (60s active)** | 4.8% &plusmn; 0.6% (single logical core) | **1.2% &plusmn; 0.2%** | **4× lower** CPU power draw |

  </div>

  <div id="bench-stress-v2" class="bench-table-panel" role="tabpanel">

| Performance Metric | Official `Game.exe` (Win32) | EasyWolf (`wolf-desktop`) | Production Advantage |
| :--- | :--- | :--- | :--- |
| **Active Memory Footprint (Heavy Title)** | 320 MiB – 850 MiB (surface leak creep) | **&lt; 314 MiB** (bounded plateau) | **Bounded RAM**; zero memory leaks |
| **GDI &amp; USER Handle Count** | Peaked at 7,400+ handles (leak) | **0 GDI Handles** (pure WGPU/DX12) | Immune to OS handle limits |
| **Large Multi-Map Save Parse** | 70.9 ms &plusmn; 7.8 ms (legacy CRT decode) | **4.7 ms &plusmn; 0.5 ms** (bulk slice ingestion) | **15× faster** save load times |
| **GPU Draw Latency (Present)** | 2.5 ms – 5.8 ms (DirectDraw wrapper) | **&lt; 0.3 ms** (direct WGPU pass) | **10× faster** GPU frame submission |
| **CPU Frame Rasterization (Fallback)** | 3.8 ms – 9.5 ms | **0.9 ms &plusmn; 0.1 ms** (SIMD-tuned softbuffer) | **4× faster** CPU rendering |
| **Continuous Audio Output Latency** | 75 ms – 110 ms (DirectSound buffer) | **&lt; 18 ms** (WASAPI low-latency buffer) | Click-to-sound tactile feedback |
| **Average CPU Utilization (60s active)** | 4.2% &plusmn; 0.5% (single logical core) | **1.1% &plusmn; 0.2%** | **4× lower** CPU power draw |

  </div>
</div>

---

## Frame-Time Jitter and Presentation

Legacy `Game.exe` relies on DirectDraw 7 and GDI window surfaces, resulting in micro-stuttering and irregular pacing on high-refresh monitors (120 Hz, 144 Hz, 240 Hz). 

EasyWolf decouples simulation ($60\text{ UPS}$) from presentation:
- In free-running mode, `FixedTimestep` caps catch-up ticks to 5 (83.33 ms), completely preventing the "spiral of death".
- On high-refresh displays, `VsyncSteps` locks ticks to whole integer sub-multiples of vblank without phase drift.

---

## Architectural Advantages Summary

```mermaid
flowchart TD
    subgraph Native["EasyWolf Native Windows Architecture (x86_64)"]
        E1["EasyWolf Runtime (Safe Rust)"] -->|"Direct Platform Abstraction"| E2["wolf-render & wolf-host"]
        E2 -->|"Direct DirectX 12 / Vulkan Pass"| E3["Modern WGPU Swapchain (< 0.3ms)"]
        E2 -->|"Direct WASAPI Driver Stream"| E4["Tactile Audio Latency (< 18ms)"]
    end

    subgraph Legacy["Official Game.exe (Win32 WoW64 Subsystem)"]
        W1["Game.exe (32-bit x86 PE)"] -->|"Legacy Win32 Subsystem"| W2["DirectDraw 7 & GDI Wrapper"]
        W2 -->|"Legacy Window Blit & Handle Churn"| W3["DirectDraw Backbuffer (2.8ms – 6.5ms)"]
        W2 -->|"DirectSound 8 Emulation"| W4["High Audio Latency (80ms – 120ms)"]
    end
```

1. **Zero GDI / DirectDraw Leaks:** 100% safe Rust linear ownership eliminates the GDI device context and DirectDraw surface leaks that crash legacy `Game.exe` after several hours of play.
2. **Instantaneous Save / Load:** Direct binary deserializers bypass wasteful string round-trips, delivering 76× faster deserialization throughput.
3. **Low-Latency Native Subsystems:** Modern WASAPI and DirectX 12/Vulkan drivers provide GPU frame submission latencies under 0.3 ms and hardware WASAPI audio buffers under 18 ms, completely eliminating legacy DirectDraw surface blit contention and DirectSound buffer lag.
4. **Energy Efficiency:** Native thread yields during dialogue pauses and message waits reduce CPU core consumption by up to 75%.

---

## Next Steps & Related Documentation

- **Memory Analysis:** Read [Memory Stability & Leak Analysis](bench_memory.md) for profiling traces.
- **Save State Throughput:** Read [Save File Parsing Throughput](bench_saves.md).
- **Diagnostics:** Inspect live in-game metrics using the [Diagnostics HUD & Telemetry](../reference/diagnostics_hud.md).
