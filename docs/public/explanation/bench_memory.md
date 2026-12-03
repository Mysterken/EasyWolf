# Memory Architecture & Cache Budgets

Idle bare-metal memory comparison, deterministic Rust RAII lifecycle, and explicit cache ceilings in EasyWolf.

---

## Deterministic Resource Lifecycle

EasyWolf relies on Rust ownership and strictly bounded caches so memory growth stays capped across long play sessions:

```mermaid
flowchart TD
    Load["Map & Asset Load"] --> Owned["Rust Ownership & Drop<br/>Previous map layers freed on transition"]
    Load --> TexLRU["Bounded Texture LRU Cache<br/>512 MiB desktop / 128 MiB web / 96-384 MiB Android"]
    Load --> AudCap["Capacity-Capped Audio Caches<br/>64 decoded SFX (Arc<[f32]>) / 4 BGM tracks (Arc<[u8]>)"]
    Owned --> Plateau["Bounded Steady-State Memory"]
    TexLRU --> Plateau
    AudCap --> Plateau
```

- **Deterministic Map Cleanup:** When maps transition, previous map tile arrays, collision bitmasks, and event bytecodes are dropped immediately through Rust's `Drop` implementation.
- **No Win32 GDI Drawing Stack:** Rendering uses WGPU or CPU `softbuffer` surfaces (`0` GDI handles).
- **Explicit Cache Ceilings:**
  - **Texture Cache:** Governed by an LRU budget (default 512 MiB on desktop, 128 MiB on web, `MemTotal / 16` clamped to 96–384 MiB on Android).
  - **Audio Streams:** Capped at `BGM_CACHE_LIMIT = 4` encoded music files (`Arc<[u8]>`).
  - **PCM Sound Effects:** Capped at `SOUND_CACHE_LIMIT = 64` decoded sound effects (`Arc<[f32]>`).

## Empirical Idle Memory Baseline (Bare-Metal Windows 11)

Measured on bare-metal **Windows 11 (x86_64)** with an **NVIDIA GeForce RTX 3060 Laptop GPU** at idle title screen across two commercial releases ($N = 5$ iterations, Mean &plusmn; &sigma;):

<div class="bench-switchable-container">
  <div class="bench-segmented-control" role="tablist">
    <button class="bench-pill-btn active" data-target="bench-mem-v3" role="tab" aria-selected="true">
      <span class="bench-pill-title">WOLF RPG v3.x Commercial Title</span>
      <span class="bench-pill-sub">Modern UTF-8 · Complex Database &amp; Multi-Map Hierarchy</span>
    </button>
    <button class="bench-pill-btn" data-target="bench-mem-v2" role="tab" aria-selected="false">
      <span class="bench-pill-title">WOLF RPG v2.x Commercial Title</span>
      <span class="bench-pill-sub">Legacy Shift-JIS · Encrypted Data.wolf Archive</span>
    </button>
  </div>

  <div id="bench-mem-v3" class="bench-table-panel active" role="tabpanel">

| Engine Profile | Idle Working Set (RAM) | Private Commit | GDI Handles | USER Handles | Presentation Architecture |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | 156.0 &plusmn; 2.1 MiB | 176.3 &plusmn; 2.5 MiB | 21 handles | 22 handles | DirectDraw &amp; GDI software rasterizer |
| **EasyWolf Hardware (Vulkan)** | 353.5 &plusmn; 4.2 MiB | 398.0 &plusmn; 3.8 MiB | **0 handles** | **17 handles** | Hardware Vulkan swapchain + discrete GPU driver |
| **EasyWolf Software Fallback** | **112.0 &plusmn; 1.8 MiB** | **97.6 &plusmn; 1.2 MiB** | **0 handles** | **16 handles** | **Pure CPU `softbuffer` (-28% RAM, -45% Commit)** |

  </div>

  <div id="bench-mem-v2" class="bench-table-panel" role="tabpanel">

| Engine Profile | Idle Working Set (RAM) | Private Commit | GDI Handles | USER Handles | Presentation Architecture |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Official `Game.exe` (Win32)** | **57.0 &plusmn; 0.8 MiB** | **70.9 &plusmn; 0.9 MiB** | 16 handles | 20 handles | DirectDraw &amp; GDI software rasterizer |
| **EasyWolf Hardware (Vulkan)** | 326.0 &plusmn; 3.5 MiB | 369.7 &plusmn; 4.1 MiB | **0 handles** | **17 handles** | Hardware Vulkan swapchain + discrete GPU driver |
| **EasyWolf Software Fallback** | 86.9 &plusmn; 1.1 MiB | **71.1 &plusmn; 0.8 MiB** | **0 handles** | **16 handles** | Pure CPU `softbuffer` (private commit parity) |

  </div>
</div>

> [!NOTE]
> **Why Hardware Vulkan Uses More Idle RAM Than Software Mode:**
> - **EasyWolf Hardware (Default):** Pre-allocates modern GPU driver state (Vulkan swapchain render targets, descriptor heaps, shader caches), accounting for the ~325–355 MiB baseline on discrete GPUs.
> - **EasyWolf Software (`--renderer software`):** Skips the GPU driver stack completely and allocates only CPU pixel buffers, landing at 87–112 MiB.
> - **Active Gameplay Profiling:** Long-session active gameplay memory traces (walking maps, opening menus/dialogues, picture bursts) will be added in the pre-`v0.1.0` benchmark refresh.

## Map Transition Lifecycle and Texture Eviction

During map transitions, EasyWolf balances cache reuse against immediate deallocation:

1. **Freed Immediately:**
   - Previous map tile arrays and collision grid bitmasks.
   - Map-local event bytecode instructions, page conditions, and local strings.
   - Temporary screen transition surface buffers.

2. **Retained Under Budget:**
   - Shared tileset texture atlases across maps (subject to the LRU byte ceiling).
   - Font glyph caches and common UI window skins.
   - Global common event definitions and system variable stores.

3. **LRU Eviction & Pinning:**
   - When total cached textures exceed the platform budget during a load, unreferenced sprites, panoramas, and pictures are evicted oldest-first.
   - Active map tilesets and currently displayed picture slots are pinned while on screen.

---

## Next Steps

- **Comparative Baselines:** Review startup and pacing baselines in [Comparative Benchmark Summary](bench_summary.md).
- **Save Pipeline:** Explore save deserialization and atomic writes in [Save State Pipeline](bench_saves.md).
- **Telemetry HUD:** Monitor live cache budgets and frame metrics in [Diagnostics HUD & Telemetry](../reference/diagnostics_hud.md).
- **Compositing Engine:** Understand picture slots and texture management in [wolf-render Architecture](internals_render.md).
