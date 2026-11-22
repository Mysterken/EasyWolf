# Architecture & Subsystems

EasyWolf is structured as a multi-tier modular workspace designed for strict platform agnosticism, deterministic gameplay execution, and memory safety.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#pipeline-data-flow">Pipeline Data Flow</a></li>
    <li><a href="#invariants--boundaries">Invariants & Boundaries</a></li>
    <li><strong>Subsections:</strong>
      <ul>
        <li><a href="explanation/arch_pipeline.html">Pipeline Data Flow & Tick Sequencing</a></li>
        <li><a href="explanation/arch_invariants.html">Architectural Invariants & Crate Boundaries</a></li>
      </ul>
    </li>
  </ul>
</details>

> [!NOTE]
> **Strict Platform Isolation Invariant:** The core simulation crates (`wolf-core`, `wolf-render`, `wolf-parsers`) maintain a zero-OS dependency boundary. They compile unconditionally to any target (`wasm32-unknown-unknown`, embedded consoles, or native desktop) without linking to OS windowing, filesystem, or audio device APIs.

<div class="arch-diagram">
  <div class="arch-layer arch-layer-top">
    <div class="arch-layer-title">🖥️ Platform Presentation Layer</div>
    <div class="arch-cards-row">
      <a href="explanation/internals_host.html#desktop-frontends" class="arch-card">
        <span class="arch-crate-name">wolf-desktop</span>
        <span class="arch-crate-desc">Desktop GUI (Windows, Linux, macOS)</span>
      </a>
      <a href="explanation/internals_host.html#mobile-frontends" class="arch-card">
        <span class="arch-crate-name">wolf-android</span>
        <span class="arch-crate-desc">Android NDK (NativeActivity, AAudio)</span>
      </a>
      <a href="explanation/internals_host.html#web-frontends" class="arch-card">
        <span class="arch-crate-name">wolf-web</span>
        <span class="arch-crate-desc">WebAssembly / PWA (Canvas, WebAudio)</span>
      </a>
    </div>
  </div>
  <div class="arch-arrow">
    <span>↑</span>
    <span class="arch-arrow-label">Framebuffers, Native Blit & Mixed Audio Callbacks</span>
  </div>
  <div class="arch-layer">
    <div class="arch-layer-title">🔌 Platform Abstraction Layer: <a href="explanation/internals_host.html"><code>wolf-host</code></a></div>
    <div class="arch-features-grid">
      <div class="arch-feature"><span>📦</span> VFS & Archive Mounts (ZIP, 7z, RAR, HTTP Streaming)</div>
      <div class="arch-feature"><span>🔊</span> Pre-decoded Sample Audio & Loop Tags</div>
      <div class="arch-feature"><span>🎹</span> BlockRing MIDI Producer (rustysynth)</div>
      <div class="arch-feature"><span>🖼️</span> Scaler, Aspect Fit & Surface Pixel Blit Formatting</div>
      <div class="arch-feature"><span>🎮</span> Pointer & winit Key Navigation</div>
      <div class="arch-feature"><span>💾</span> DiskLibrary Shelf, SaveStore & PatchStore</div>
    </div>
  </div>
  <div class="arch-arrow">
    <span>↑</span>
    <span class="arch-arrow-label">Scene Graph Draw Lists, Sound Events & VFS File Requests</span>
  </div>
  <div class="arch-core-grid">
    <div class="arch-layer">
      <div class="arch-layer-title">⚙️ Simulation Engine: <a href="explanation/internals_core.html"><code>wolf-core</code></a></div>
      <div class="arch-features-list">
        <div>• Event VM (100+ Bytecode Opcodes)</div>
        <div>• Variable Store & MINSTD 16807 PRNG</div>
        <div>• Tilemap & Collision Physics Engine</div>
        <div>• Multi-Era Save Serialization</div>
      </div>
    </div>
    <div class="arch-layer">
      <div class="arch-layer-title">🎨 Compositing & Typography: <a href="explanation/internals_render.html"><code>wolf-render</code></a></div>
      <div class="arch-features-list">
        <div>• Deterministic CPU Software 2D Rasterizer</div>
        <div>• 7-Layer Picture Stack (Unbounded BTreeMap)</div>
        <div>• Pixel-Accurate GDI Proportional Typography</div>
        <div>• 9-Slice Window Skins & Wipe Transitions</div>
      </div>
    </div>
  </div>
  <div class="arch-arrow">
    <span>↑</span>
    <span class="arch-arrow-label">Stateless Typed ASTs, Map Geometry & In-Memory Package Slices</span>
  </div>
  <div class="arch-layer arch-layer-bottom">
    <div class="arch-layer-title">📜 Stateless Binary ASTs: <a href="explanation/internals_parsers.html"><code>wolf-parsers</code></a></div>
    <div class="arch-features-grid">
      <div class="arch-feature"><span>✨</span> binrw ASTs: Game.dat, DataBase.dat, TileSetData.dat, MapTree.dat</div>
      <div class="arch-feature"><span>🗺️</span> Map & Save Parsers: Map*.mps, Save*.sav across v2.00–v3.73</div>
      <div class="arch-feature"><span>📦</span> In-memory readers for folders, ZIPs, and standard editor packages</div>
    </div>
  </div>
</div>

## Pipeline Data Flow

Execution proceeds deterministically from static binary decoding to hardware presentation:

1. **Format Decoding (`wolf-parsers`):** Stateless parsers read binary `.dat`, `.mps`, and `.sav` files from disk, memory, or standard game packages into strongly typed Rust AST structs. Parsing is side-effect-free with no dependence on operating system services.
2. **Simulation Tick (`wolf-core`):** The Event VM steps game simulation at a fixed 60 ticks per second:
   - Interprets parallel and autorun event commands across active maps and common events.
   - Evaluates variable operations in 64-bit arithmetic, saturating results to ±2,000,000,000 before storing them as 32-bit integers.
   - Steps hero and NPC move routes with half-tile cadence (4 ticks per half-step) and vertical-first diagonal wall sliding.
3. **Scene Compositing (`wolf-render`):**
   - Renders multi-layer tilemaps with dynamic layer counts, autotile animations, and star/triangle pass separation.
   - Composites pictures across a 7-slot priority stack with rotation, color tone offsets, and alpha transparency.
   - Outlines text glyphs with pixel-accurate GDI-proportional metrics via `skrifa` (Google Fonts' Fontations, `read-fonts` tables) and fills them with `zeno`.
4. **Host Integration (`wolf-host`):**
   - Coordinates file input via virtual filesystem (VFS) abstractions, with HTTP range streaming for remote archives.
   - Synthesizes MIDI background music using `rustysynth` on a dedicated worker thread (`BlockRing`), buffering audio blocks safely ahead of the audio callback.
   - Mixes audio channels with loop-point tags (`<LOOPSTART>`, `<LOOPLENGTH>`) pre-decoded into memory.
   - Drives aspect-ratio preservation and surface pixel blit formatting.
5. **Platform Frontend (`wolf-desktop`, `wolf-android`, `wolf-web`):**
   - Pure presentation shells that handle OS window lifecycle, touch gestures, native canvas rendering, and sound device buffers.

## Invariants & Boundaries

- **Zero Gameplay Logic in Frontends:** Platform frontends never parse event commands, evaluate opcodes, or manipulate game variables. All gameplay state lives entirely in `wolf-core`.
- **Clean-Room Boundary:** Core crates (`wolf-parsers`, `wolf-core`, `wolf-render`) contain zero OS-specific imports (`std::os`), allowing seamless targeting of non-POSIX and embedded targets.
- **Steady-State Zero Allocations:** The hot gameplay loop executes with zero heap allocations per tick during steady-state simulation.
