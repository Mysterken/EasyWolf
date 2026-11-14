# Pipeline Data Flow & Tick Sequencing

Detailed overview of the EasyWolf data processing pipeline, fixed-timestep simulation loop, and multi-pass scene compositing architecture.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#crate-data-flow-architecture">Crate Data Flow Architecture</a></li>
    <li><a href="#the-fixed-simulation-loop--60-ups">The Fixed Simulation Loop (60 UPS)</a></li>
    <li><a href="#multi-pass-scene-compositing-pipeline">Multi-Pass Scene Compositing Pipeline</a></li>
    <li><a href="#audio-and-input-synchronization">Audio and Input Synchronization</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps & Related Documentation</a></li>
  </ul>
</details>

## Crate Data Flow Architecture

EasyWolf enforces a unidirectional, deterministic data flow across cleanly isolated crate boundaries:

<div class="pipeline-flow">
  <!-- Stage 1: Ingestion & Input -->
  <div class="pipeline-stage pipeline-stage-io">
    <div class="pipeline-stage-header">
      <div class="pipeline-stage-title">📦 Stage 1: Ingestion & Platform Abstraction</div>
      <span class="pipeline-stage-badge">wolf-host</span>
    </div>
    <div class="pipeline-grid">
      <div class="pipeline-card">
        <div class="pipeline-card-title">📁 Virtual File System (VFS)</div>
        <div class="pipeline-card-desc">Mounts loose folders, ZIP, 7z, RAR archives, and HTTP range streaming.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">🎮 Input Capture</div>
        <div class="pipeline-card-desc">Samples keyboard, gamepad axes, and touch gestures into zero-lag state snapshots.</div>
      </div>
    </div>
  </div>
  <div class="pipeline-connector">
    <span>↓</span>
    <span class="pipeline-connector-label">In-Memory Game Package & Asset Slices</span>
  </div>
  <!-- Stage 2: Binary AST Decoding -->
  <div class="pipeline-stage pipeline-stage-parsers">
    <div class="pipeline-stage-header">
      <div class="pipeline-stage-title">📜 Stage 2: Stateless Binary AST Decoding</div>
      <span class="pipeline-stage-badge">wolf-parsers</span>
    </div>
    <div class="pipeline-grid">
      <div class="pipeline-card">
        <div class="pipeline-card-title">📦 Package Readers</div>
        <div class="pipeline-card-desc">Reads standard game packages bundled by the editor directly in memory without staging files to disk.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">🧩 Binary AST Decoders</div>
        <div class="pipeline-card-desc">Decodes <code>Game.dat</code>, <code>Map*.mps</code>, and <code>DataBase.dat</code> into strongly typed, side-effect-free Rust ASTs.</div>
      </div>
    </div>
  </div>
  <div class="pipeline-connector">
    <span>↓</span>
    <span class="pipeline-connector-label">Typed Game Database & Map Geometry ASTs</span>
  </div>
  <!-- Stage 3: Core Simulation -->
  <div class="pipeline-stage pipeline-stage-core">
    <div class="pipeline-stage-header">
      <div class="pipeline-stage-title">⚙️ Stage 3: Deterministic Simulation Engine</div>
      <span class="pipeline-stage-badge">wolf-core</span>
    </div>
    <div class="pipeline-grid">
      <div class="pipeline-card">
        <div class="pipeline-card-title">⏱️ 60 UPS Fixed Accumulator</div>
        <div class="pipeline-card-desc">Enforces fixed 16.66ms tick cadence with spiral-of-death capping at 100ms.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">🧠 Event VM & Bytecode Interpreter</div>
        <div class="pipeline-card-desc">Executes 100+ opcodes, parallel event loops, and common events with call stack management.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">🌍 World State & Collision Physics</div>
        <div class="pipeline-card-desc">Hero/NPC half-tile move routes, diagonal wall sliding, and MINSTD 16807 PRNG.</div>
      </div>
    </div>
  </div>
  <div class="pipeline-connector">
    <span>↓</span>
    <span class="pipeline-connector-label">Scene Graph Draw Lists, Sound Events & Picture Commands</span>
  </div>
  <!-- Stage 4: Compositing & Sound -->
  <div class="pipeline-stage pipeline-stage-render">
    <div class="pipeline-stage-header">
      <div class="pipeline-stage-title">🎨 Stage 4: Compositing & Audio Synthesis</div>
      <span class="pipeline-stage-badge">wolf-render & wolf-host</span>
    </div>
    <div class="pipeline-grid">
      <div class="pipeline-card">
        <div class="pipeline-card-title">🖌️ 7-Stage Software Rasterizer</div>
        <div class="pipeline-card-desc">Composites terrain, Y-sorted character sprites, overhead star tiles, and fog into RGBA framebuffers.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">📐 Picture & Typography Engine</div>
        <div class="pipeline-card-desc">Evaluates <code>BTreeMap</code> picture slots (IDs below & above map) with pixel-accurate GDI text spacing.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">🔊 Audio Mixer & MIDI Producer</div>
        <div class="pipeline-card-desc">Pre-decoded sample streams with loop points and threaded <code>BlockRing</code> MIDI synthesizer.</div>
      </div>
    </div>
  </div>
  <div class="pipeline-connector">
    <span>↓</span>
    <span class="pipeline-connector-label">Rendered Framebuffers & Native Audio Streams</span>
  </div>
  <!-- Stage 5: Frontends -->
  <div class="pipeline-stage pipeline-stage-frontends">
    <div class="pipeline-stage-header">
      <div class="pipeline-stage-title">🖥️ Stage 5: Hardware Platform Presentation</div>
      <span class="pipeline-stage-badge">Platform Frontends</span>
    </div>
    <div class="pipeline-grid">
      <div class="pipeline-card">
        <div class="pipeline-card-title">💻 wolf-desktop</div>
        <div class="pipeline-card-desc">winit windowing, softbuffer blitting, and physical controller input across Windows, Linux, macOS.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">📱 wolf-android</div>
        <div class="pipeline-card-desc">Android NDK NativeActivity, low-latency AAudio streams, and multi-touch on-screen controls.</div>
      </div>
      <div class="pipeline-card">
        <div class="pipeline-card-title">🌐 wolf-web</div>
        <div class="pipeline-card-desc">WebAssembly runtime, HTML5 Canvas / WebGL2 presentation, and WebAudio playback in modern browsers.</div>
      </div>
    </div>
  </div>
</div>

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

Each frame, `wolf-render` composites game elements into the software framebuffer using a strict 7-stage painter's algorithm:

<div class="scene-passes-row">
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 1</span>
    <span class="scene-pass-name">Panorama</span>
    <span class="scene-pass-desc">Clear color & scrolling background parallax</span>
  </div>
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 2</span>
    <span class="scene-pass-name">Ground Layer</span>
    <span class="scene-pass-desc">Layer 0 non-star autotiles & terrain base</span>
  </div>
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 3</span>
    <span class="scene-pass-name">Middle & Actors</span>
    <span class="scene-pass-desc">Layers 1..N + Y-sorted NPC & Hero sprites</span>
  </div>
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 4</span>
    <span class="scene-pass-name">Overhead Stars</span>
    <span class="scene-pass-desc">Layers 0..N star & triangle pass tiles</span>
  </div>
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 5</span>
    <span class="scene-pass-name">Fog & Weather</span>
    <span class="scene-pass-desc">Independent scrolling fog texture overlays</span>
  </div>
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 6</span>
    <span class="scene-pass-name">Picture Engine</span>
    <span class="scene-pass-desc">UI, text, and window overlays (BTreeMap slots)</span>
  </div>
  <div class="scene-pass-chip">
    <span class="scene-pass-number">Pass 7</span>
    <span class="scene-pass-name">Transitions</span>
    <span class="scene-pass-desc">Screen tones, flashes, shakes & rule wipes</span>
  </div>
</div>

### Composition Stage Specifications

| Pass | Stage | Implementation Detail |
|:---|:---|:---|
| **Pass 1** | **Clear & Panorama** | Clears the 32-bit RGBA framebuffer and renders the looping background panorama with camera parallax offsets. |
| **Pass 2** | **Ground Layer** | Renders terrain layer 0 with `StarFilter::NonStarOnly`, handling autotile quadrant assembly. |
| **Pass 3** | **Middle Layers & Actors** | Renders map layers 1 through $N$ non-star tiles. Blits player and NPC character sheets, depth-sorted by vertical $Y$ coordinate; on the same row, events whose page has the "Above Characters" option are drawn last. |
| **Pass 4** | **Overhead Star Tiles** | Renders star-pass tiles across all layers (`StarFilter::StarOnly`), occluding characters walking beneath overhead roofs or trees. |
| **Pass 5** | **Environmental Fog** | Applies independent scrolling fog textures with additive or alpha blend modes. |
| **Pass 6** | **Picture & Typography Stack** | Evaluates picture slots (`BTreeMap<i32, PictureSlot>`). Negative IDs render below map windows; positive IDs render on top. Typesets dialogue with pixel-accurate GDI spacing. |
| **Pass 7** | **Post-Processing & Transitions** | Applies screen color tone shifts (`[R, G, B]` offsets), screen flash highlights, screen shake displacements, and rule-based grayscale wipe transitions. |

---

## Audio and Input Synchronization

1. **Zero-Lag Input Sampling:** Frontends write raw physical input states (keyboard, touch, controller) directly to `wolf-host`. At the start of each simulation tick, `wolf-core` snapshots active button states.
2. **Dedicated MIDI Producer Thread:** MIDI playback synthesized via `rustysynth` runs on a background worker thread via `BlockRing`, buffering synthesis blocks ahead of the audio callback to prevent audio buffer underruns (`xruns`).
3. **Decoded Audio Streaming:** BGM and sound effects with custom loop tags (`LOOPSTART`, `LOOPLENGTH`) are pre-decoded into memory streams with sample-accurate loop boundary wrapping.

---

## Next Steps & Related Documentation

- **Crate Internals:** Read [wolf-core Architecture](internals_core.md), [wolf-render 2D Compositing](internals_render.md), and [wolf-host Abstraction](internals_host.md).
- **Execution Semantics:** Understand [The Fixed Simulation Loop (60 UPS)](semantics_tick.md) and [Event Execution Model](semantics_events.md).
- **Architectural Invariants:** Explore [Architectural Invariants & Crate Boundaries](arch_invariants.md).
- **Contributing & Auditing:** See [Regression & Golden Audits](../../guides/contrib_regression.md).