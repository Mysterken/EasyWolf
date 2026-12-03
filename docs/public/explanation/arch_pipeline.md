# Pipeline Data Flow & Tick Sequencing

Detailed overview of the EasyWolf data processing pipeline, fixed-timestep simulation loop, and multi-pass scene compositing architecture.

## Crate Data Flow Architecture

EasyWolf enforces a unidirectional, deterministic data flow across cleanly isolated crate boundaries:

```mermaid
flowchart TD
    S1["<b>Stage 1: Ingestion & Platform Abstraction (wolf-host)</b><br/>Layered VFS (Data/, ZIP, 7z, RAR, .wolf, HTTP Range) + Input snapshots"]
    S2["<b>Stage 2: Stateless Binary AST Decoding (wolf-parsers)</b><br/>In-memory package readers + binrw decoders for Game.dat, Map*.mps, DataBase.dat"]
    S3["<b>Stage 3: Deterministic Simulation Engine (wolf-core)</b><br/>60 UPS accumulator (cap 5 ticks / 83.33 ms), Event VM (100+ opcodes), half-tile physics, MINSTD PRNG"]
    S4["<b>Stage 4: Compositing & Audio Synthesis (wolf-render & wolf-host)</b><br/>7-stage software/GPU scene compositor, BTreeMap picture stack, skrifa/zeno typography, BlockRing MIDI"]
    S5["<b>Stage 5: Platform Presentation</b><br/>wolf-desktop (winit + wgpu/softbuffer) · wolf-android (NativeActivity + Vulkan/AAudio) · wolf-web (WASM + WebGL2/WebAudio)"]

    S1 -->|"In-Memory Package & Asset Slices"| S2
    S2 -->|"Typed Database & Map ASTs"| S3
    S3 -->|"Scene Descriptions, Sound Events & Picture State"| S4
    S4 -->|"Rendered Framebuffers / GPU Targets & Audio"| S5
```

---

## The Fixed Simulation Loop & Frame Lifecycle

EasyWolf decouples simulation updates (**60 Updates Per Second**) from visual frame presentation to ensure physics determinism across variable display refresh rates (60Hz, 120Hz, 144Hz, 240Hz). The lifecycle of each presented frame coordinates input ingestion, discrete simulation stepping, scene graph generation, and hardware presentation:

```mermaid
flowchart LR
    subgraph Host["wolf-host: Ingestion"]
        In["Input & Window Events"]
        VFS["VFS Asset Slices"]
    end

    subgraph Core["wolf-core: Deterministic Simulation"]
        Tick["60 UPS Timestep Scheduler<br/>(FixedTimestep / VsyncSteps)"]
        VM["Event VM & World State<br/>(Opcodes, Routes, Physics)"]
        DrawList["Scene Graph & Draw Commands"]
    end

    subgraph Render["wolf-render: Compositing"]
        Raster["7-Stage Scene Compositor<br/>(Terrain, Sprites, Pictures)"]
        FB["Row-Major RGBA Framebuffer"]
    end

    subgraph Out["Platform Presentation"]
        Disp["Display Surface<br/>(Softbuffer / WebGL / ANativeWindow)"]
    end

    In --> Tick
    VFS --> VM
    Tick --> VM
    VM --> DrawList
    DrawList --> Raster
    Raster --> FB
    FB --> Disp
```

> [!TIP]
> **Detailed Timing & Scheduler Mechanics:** For a complete breakdown of the monotonic clock sampling loop, free-running vs VSync-locked modes, and spiral-of-death backlog guards (`MAX_CATCH_UP_TICKS = 5`), see the dedicated reference: [Fixed Simulation Tick (60 UPS Loop)](semantics_tick.md).

### Key Simulation Loop Invariants
1. **Spiral-of-Death Protection:** The accumulated time is strictly bounded to prevent cascading lag spikes. If frame time exceeds real-time allowances, excess backlog is dropped to maintain fluid interactivity.
2. **Deterministic PRNG:** Random dice rolls (`MINSTD 16807`) execute exclusively within tick steps, guaranteeing replay reproducibility.
3. **Discrete Half-Tile Cadence:** Player and NPC move routes step in discrete 4-tick half-tile increments (`DEFAULT_WALK_TICKS = 8` per full tile at standard walk speed).

---

## Multi-Pass Scene Compositing Pipeline

Each frame, `wolf-render` composites game elements into the software framebuffer (or batched GPU `DrawList`) using a 7-stage painter's algorithm:

### Composition Stage Specifications

| Pass | Stage | Implementation Detail |
|:---|:---|:---|
| **Pass 1** | **Clear & Panorama** | Clears the 32-bit RGBA framebuffer and renders the looping background panorama with camera parallax offsets. |
| **Pass 2** | **Ground Layer** | Renders terrain layer 0 with `StarFilter::NonStarOnly`, handling autotile quadrant assembly. |
| **Pass 3** | **Middle Layers & Actors** | Renders map layers 1 through $N$ non-star tiles. Blits player and NPC character sheets, depth-sorted by vertical $Y$ coordinate; on the same row, events whose page has the "Above Characters" option are drawn last. |
| **Pass 4** | **Overhead Star Tiles** | Renders star-pass tiles across all layers (`StarFilter::StarOnly`), occluding characters walking beneath overhead roofs or trees. |
| **Pass 5** | **Environmental Fog** | Applies independent scrolling fog textures with additive or alpha blend modes. |
| **Pass 6** | **Picture & Typography Stack** | Evaluates picture slots (`BTreeMap<i32, Picture>`). Negative IDs render inside the scene (layers `UnderneathAll` through `AboveStars`); non-negative IDs render in screen space (`AfterScene` and `AfterWindows`). Typesets dialogue with pixel-accurate GDI spacing. |
| **Pass 7** | **Post-Processing & Transitions** | Applies screen color tone shifts (`[R, G, B]` offsets), screen flash highlights, screen shake displacements, and rule-based grayscale wipe transitions. |

---

## Audio and Input Synchronization

1. **Zero-Lag Input Sampling:** Frontends write raw physical input states (keyboard, touch, controller) directly to `wolf-host`. At the start of each simulation tick, `wolf-core` snapshots active button states.
2. **Dedicated MIDI Producer Thread:** MIDI playback synthesized via `rustysynth` runs on a background worker thread via `BlockRing`, buffering synthesis blocks ahead of the audio callback to prevent audio buffer underruns (`xruns`).
3. **Decoded Audio Streaming:** BGM and sound effects with custom loop tags (`LOOPSTART`, `LOOPLENGTH`) are decoded into memory streams with sample-accurate loop boundary wrapping.

---

## Next Steps & Related Documentation

- **Crate Internals:** Read [wolf-core Architecture](internals_core.md), [wolf-render 2D Compositing](internals_render.md), and [wolf-host Abstraction](internals_host.md).
- **Execution Semantics:** Understand [The Fixed Simulation Loop (60 UPS)](semantics_tick.md) and [Event Execution Model](semantics_events.md).
- **Architectural Invariants:** Explore [Architectural Invariants & Crate Boundaries](arch_invariants.md).
- **Contributing & Auditing:** See [Regression & Golden Audits](../guides/contrib_regression.md).