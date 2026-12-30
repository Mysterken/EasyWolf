# Architecture & Subsystems

EasyWolf is structured as a multi-tier modular workspace designed for strict platform agnosticism, deterministic gameplay execution, and memory safety.

> [!NOTE]
> **Strict Platform Isolation Invariant:** The core simulation crates (`wolf-core`, `wolf-render`, `wolf-parsers`) maintain a zero-OS dependency boundary. They compile unconditionally to any target (`wasm32-unknown-unknown`, embedded consoles, or native desktop) without linking to OS windowing, filesystem, or audio device APIs.

```mermaid
flowchart TD
    Parsers["<b>wolf-parsers</b><br/>Stateless binrw ASTs: Game.dat, DataBase.dat, TileSetData.dat, MapTree.dat, Map*.mps, Save*.sav, .wolf"]
    Core["<b>wolf-core</b><br/>Event VM (100+ opcodes), VariableStore, MINSTD PRNG, Physics, Multi-Era Saves"]
    Render["<b>wolf-render</b><br/>CPU Software 2D Rasterizer, Optional GPU Batcher, 7-Slot Picture Stack, skrifa/zeno Typography"]
    Video["<b>wolf-video</b><br/>Ogg Theora, H.264 MP4 &amp; AVI decoders and player"]
    Host["<b>wolf-host</b> + <b>wolf-host-ui</b> / <b>wolf-ui</b><br/>Layered VFS, Audio/MIDI (BlockRing), Scaler, SaveStore, PatchStore, Slint Overlays"]
    Packer["<b>wolf-packer</b><br/>Zero-Toolchain Repacker (--pack)"]
    Native["<b>wolf-native</b><br/>Sound player of the native front ends"]
    Desktop["<b>wolf-desktop</b><br/>winit + wgpu/softbuffer"]
    Android["<b>wolf-android</b><br/>NativeActivity + Vulkan/AAudio"]
    Web["<b>wolf-web</b><br/>WASM + WebGL2/WebAudio"]
    Tools["<b>wolf-tools</b><br/>21 QA, Fuzzing &amp; Bench CLIs"]

    Parsers -->|"Typed ASTs & ByteSource Slices"| Core
    Parsers --> Render
    Parsers --> Packer
    Core -->|"World State & Scene Description"| Render
    Core --> Host
    Render --> Video
    Video -->|"Decoded pictures"| Host
    Render -->|"Framebuffers / GPU DrawLists"| Host
    Host -->|"Frames, Audio & Overlays"| Desktop
    Host -->|"Frames, Audio & Overlays"| Android
    Host -->|"Frames, Audio & Overlays"| Web
    Host -->|"Headless Runner & Trace"| Tools
    Host --> Native
    Native --> Desktop
    Native --> Android
    Packer -->|"Standalone Exports"| Desktop
```

## Subsections

* [Pipeline Data Flow & Tick Sequencing](explanation/arch_pipeline.md): Unidirectional crate pipeline, fixed 60 UPS tick loop, and 7-stage scene compositing.
* [Architectural Invariants & Crate Boundaries](explanation/arch_invariants.md): Crate isolation rules, memory safety guarantees, zero-allocation tick verification, and supported target triples.

## Pipeline Data Flow

Execution proceeds deterministically from static binary decoding to hardware presentation:

1. **Format Decoding (`wolf-parsers`):** Stateless parsers read binary `.dat`, `.mps`, and `.sav` files from disk, memory, or standard game packages into strongly typed Rust AST structs. Parsing is side-effect-free with no dependence on operating system services.
2. **Simulation Tick (`wolf-core`):** The Event VM steps game simulation at a fixed 60 ticks per second:
   - Interprets parallel and autorun event commands across active maps and common events.
   - Evaluates variable operations in 64-bit arithmetic, saturating results to ±2,000,000,000 before storing them as 32-bit integers.
   - Steps hero and NPC move routes (8 ticks per full tile by default, or 4 ticks per half-step in half-tile mode) with vertical-first diagonal wall sliding.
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
