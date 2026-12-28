# Codebase Architecture & Internals

This page explains how the EasyWolf crates fit together, and the responsibilities and key invariants of each crate. It is written for contributors who need to find where a behavior lives. EasyWolf is a clean-room Rust reimplementation of the WOLF RPG Editor runtime; `Game.exe` is the original runtime it reimplements.

Related pages: [Architecture](architecture.md) (high-level design), [Engine Execution Semantics](engine_semantics.md) (observable game behavior), [Binary Format Specifications](formats.md) and [Declarative Schemas](schemas/README.md) (file layouts), [Contributing Workflow](contributing_workflow.md) (how to implement or debug an opcode).

## Subsystem Architecture Map

Dependency direction: `wolf-render` uses `wolf-core` and `wolf-parsers`; `wolf-video` uses `wolf-render`; `wolf-host` uses all four; `wolf-host-ui` bridges `wolf-host` and `wolf-ui` (the compiled Slint UI, which uses no engine crate); each frontend uses `wolf-host`, `wolf-host-ui`, and the core library crates and none uses another frontend. The two native frontends also share `wolf-native` (the sound player), which uses `wolf-core` and `wolf-host`. Headless tools (`wolf-tools`) depend on `wolf-host` without `wolf-host-ui` or `slint`.

<div id="crate-matrix-widget" class="internals-widget-container">
  <div class="internals-widget-header">
    <div class="internals-widget-title">
      <span>Interactive Crate Hierarchy &amp; Invariants Inspector</span>
      <span class="widget-badge">LIVE REPO MATRIX</span>
    </div>
    <div class="crate-filter-pills">
      <button class="crate-pill-btn active" data-filter="all">All Crates</button>
      <button class="crate-pill-btn" data-filter="core">Core &amp; AST</button>
      <button class="crate-pill-btn" data-filter="media">Graphics &amp; Audio</button>
      <button class="crate-pill-btn" data-filter="tooling">UI &amp; Tooling</button>
      <button class="crate-pill-btn" data-filter="frontends">Frontends</button>
    </div>
  </div>
  <div class="crate-cards-grid">
    <div class="crate-interactive-card" data-crate="wolf-parsers">
      <span class="crate-card-title">wolf-parsers</span>
      <span class="crate-card-tag">Binary ASTs &amp; Formats</span>
    </div>
    <div class="crate-interactive-card selected" data-crate="wolf-core">
      <span class="crate-card-title">wolf-core</span>
      <span class="crate-card-tag">Event VM &amp; Simulation</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-render">
      <span class="crate-card-title">wolf-render</span>
      <span class="crate-card-tag">2D Rasterizer &amp; Text</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-video">
      <span class="crate-card-title">wolf-video</span>
      <span class="crate-card-tag">Video Decoders</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-host">
      <span class="crate-card-title">wolf-host</span>
      <span class="crate-card-tag">VFS &amp; Audio Mixer</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-ui">
      <span class="crate-card-title">wolf-ui</span>
      <span class="crate-card-tag">Compiled Slint UI</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-host-ui">
      <span class="crate-card-title">wolf-host-ui</span>
      <span class="crate-card-tag">Slint Overlay Bridges</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-packer">
      <span class="crate-card-title">wolf-packer</span>
      <span class="crate-card-tag">Standalone Repacker</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-tools">
      <span class="crate-card-title">wolf-tools</span>
      <span class="crate-card-tag">21 QA &amp; Audit CLIs</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-web">
      <span class="crate-card-title">wolf-web</span>
      <span class="crate-card-tag">WASM &amp; Range Streaming</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-native">
      <span class="crate-card-title">wolf-native</span>
      <span class="crate-card-tag">Native Sound Player</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-desktop">
      <span class="crate-card-title">wolf-desktop</span>
      <span class="crate-card-tag">Native OS Windowing</span>
    </div>
    <div class="crate-interactive-card" data-crate="wolf-android">
      <span class="crate-card-title">wolf-android</span>
      <span class="crate-card-tag">APK &amp; Touch Controls</span>
    </div>
  </div>
  <div class="crate-inspector-panel">
    <div class="crate-inspector-grid">
      <div class="crate-inspector-box">
        <h4 class="inspector-crate-name">wolf-core</h4>
        <p class="inspector-crate-desc">Platform-agnostic Event VM, 100+ bytecode opcodes, variable store, and 60 Hz simulation</p>
        <ul class="crate-meta-list" style="margin-top: 10px;">
          <li><span style="color:#94a3b8;">Primary Entry:</span> <code class="inspector-entry-point">EventRunner::new(), EventRunner::tick(...)</code></li>
          <li><span style="color:#94a3b8;">Upstream Deps:</span> <span class="inspector-upstream">wolf-parsers</span></li>
          <li><span style="color:#94a3b8;">Downstream:</span> <span class="inspector-downstream">wolf-render, wolf-host, frontends</span></li>
        </ul>
      </div>
      <div class="crate-inspector-box">
        <h4>Clean-Room Isolation &amp; Boundaries</h4>
        <p><strong style="color:#f87171;">Strict Boundaries:</strong> <span class="inspector-boundaries">No OS clock, no audio hardware, no windowing handles, zero disk/VFS access.</span></p>
        <p><strong style="color:#34d399;">Guaranteed Invariants:</strong> <span class="inspector-invariants">Bit-exact deterministic ticks; 0 heap allocations in steady-state loop; runaway loop guards.</span></p>
        <div style="margin-top: 10px;">
          <a class="inspector-doc-link" href="explanation/internals_core.html" style="font-size: 12px; font-weight: 700; color: #ff7043;">Explore wolf-core Specification →</a>
        </div>
      </div>
    </div>
  </div>
</div>

## `wolf-parsers`: Binary Formats & Parsers

Decoders parse on-disk structures into typed Rust values. They use `binrw` for fixed-layout structures and hand-written code for variable-length or compressed data. The `.ksy` files in [Declarative Schemas](schemas/README.md) are independent reference schemas, not decoder input. File layouts are described in [Binary Format Specifications](formats.md). Paths below are in `crates/wolf-parsers/src/`.

- **Headers:** Each format has its own header check (for example `WOLFM` for the map header). `MapTree.dat` has no text signature, only a fixed zero prefix and marker bytes.
- **Save containers** (`save_cipher.rs`): the obfuscated, versioned container of `.sav` files, read and written so saves work in both programs.
- **Obfuscated v2.0x `.dat` files** (`legacy_cipher.rs`): undone before parsing.
- **Game packages:** EasyWolf reads games packaged by the editor in RAM through a `ByteSource` (a byte slice in memory, or a positional file reader such as the Android asset reader in `crates/wolf-android/src/files.rs`) via the `ContainerProvider` seam, without writing decoded package data to storage.

## `wolf-core`: Event VM & Simulation

`wolf-core` is the platform-agnostic engine core. It has no audio I/O, windowing or filesystem access, and it never reads a clock: the host calls it to advance the simulation one tick (one game-logic update, at the game's frame rate) at a time.

- **Save layouts** (`StateLayout::from_magic` in `save/native_state.rs`): `Version200` covers the WOLF 2.x builds; `Version224`, `Version300` and `Version300Utf8` are 3.x layouts (`Version224` is the Sample Game build). `wolf-parsers` only decodes the container.

### Command Dispatch

An event is a script of numbered commands attached to a map tile or called as a common event. The interpreter (the "Event VM") executes them one tick at a time.

The host drives `wolf-core` through `EventRunner` (`crates/wolf-core/src/event/`), which owns the `EventInterpreter` and `EventWorld` and holds the trigger logic (autorun, parallel events, action-key and touch triggers). Commands are decoded `EventCommand` lists executed by a single dispatch `match` in `EventInterpreter::resume` (`crates/wolf-core/src/interpreter/dispatch.rs`). The `OPCODE_*` constants in `interpreter/mod.rs` name the recognised commands; any other command is skipped and recorded, and the host reads the list with `EventRunner::take_unsupported`. `EventInterpreter` runs the commands and `EventWorld` holds the shared world state they read and write.

Command codes in parentheses below are WOLF's event command numbers and are examples; the `OPCODE_*` constants are the complete list. `EventInterpreter::resume` in `dispatch.rs` routes every command to domain handlers in `dispatch/{audio,flow,prompts,screen,system,variables,world_events}.rs` and the helper modules under `crates/wolf-core/src/interpreter/`:

- `scope.rs`: operand resolution (`Scope`). `VarRef` and `EventScope` live in `crates/wolf-core/src/variables.rs`.
- `opcodes_control.rs`: loops, labels, cases, common-event and map-event calls, and string conditions.
- `opcodes_numeric.rs`: variable operations (121) and the number helpers the other handlers share.
- `opcodes_string.rs`: string operations (122) and the text input window.
- `opcodes_info.rs`: command 124 (reads other values, including system information, into a variable).
- `opcodes_database.rs`: database cells (250), CSV import and export (251), dynamic rows (252), queries (255) and temporary database row/column operations (257).
- `opcodes_display.rs`: message and choice windows, screen tone and flash, map zoom and scrolling, and condition evaluation (`evaluate_condition`).
- `opcodes_picture.rs`: picture commands (150).
- `opcodes_audio.rs`: sound commands (140).
- `opcodes_world.rs`: transfers, erase and route targets, party, and save and load.

### Variable Storage & Arithmetic Invariants

- **32-bit storage, 64-bit arithmetic:** Variables are stored as `i32`. Command 121 (variable operation) computes in 64 bits and clamps the `+ - *` results to ±2,000,000,000 (`VARIABLE_LIMIT` in `opcodes_numeric.rs`); `/` and `%` use the same saturating path but cannot overflow. A per-operation `CLAMP` flag narrows the limit to ±999,999 (`VARIABLE_CLAMP_LIMIT`).
- **MINSTD 16807 PRNG:** Random values for command 121 and the route commands share one linear congruential generator, `X(n+1) = (X(n) * 16807) mod 2147483647`, which steps again whenever the state exceeds `2,000,000,000` (`random.rs`). The algorithm and re-step rule follow `Game.exe`'s event generator for the UTF-8 3.x game. EasyWolf is deterministic for a given seed; hosts seed it from the clock, and tests fix it.

### Movement Physics & Wall Sliding

- **Step pacing:** A step of `n` half-tiles takes `tile_size × 2 × n ÷ advance` ticks, at least 1, where `advance` is the quarter pixels per tick from the hero or event speed table for the move speed (`SystemInfo::step_duration` in `system_info.rs`). `DEFAULT_WALK_TICKS = 8` in `player.rs` is the player's default ticks per tile step.
- **8-direction wall sliding:** A blocked diagonal step moves along whichever orthogonal direction is open (`Player::try_step` in `player.rs`); `collision.rs` decides whether a step is open.
- **Chained-step cancellation:** A step chained from the previous arrival tick is dropped before it begins when its direction is no longer allowed, or, with on-screen controls, is no longer held (`begin_tick`, `cancel_unstarted_chained_step`). A keyboard or gamepad release keeps the step.

## `wolf-render`: 2D Rasterization & Compositing

Paths below are in `crates/wolf-render/src/`.

- **Software framebuffer:** The rasterizer runs on the CPU and writes RGBA pixels into a framebuffer, which is the render output. `wolf-host`'s scaler converts it to `0x00RRGGBB` for presentation through softbuffer, the CPU fallback to wgpu on desktop and Android.
- **Picture layers:** In games using the Ver 2 picture behavior (a per-game setting; `PictureSlot::VER2_STACK`), pictures composite across 7 layers chosen by picture ID range; older games use a legacy order (`picture/mod.rs`). See [Engine Execution Semantics](engine_semantics.md) for picture order.
- **Tone:** The scene and map layer is tinted per channel with integer math, clamped to 0..=255 (`tone.rs`). The first five picture layers sit inside the scene and are tinted; the last two (`AfterScene`, `AfterWindows`) are screen-space and are not.
- **Typography:** Glyph advances are rounded to integers to follow the original runtime's text layout (`font_engine.rs`). `font_face.rs` reads a face's tables in place with `skrifa` and outlines a glyph only when it is first drawn (filled by `zeno`), so a CJK face costs its file and a character map, not the 330 to 482 MiB an eagerly outlined one did.

## `wolf-host`: Platform Abstraction Layer

Paths below are in `crates/wolf-host/src/`.

- **Engine host** (`engine/mod.rs`, `EngineHost`): holds the game state of the engine and wires `wolf-core`, `wolf-render`, the VFS and audio together. A frontend sets `EngineHost::input`, calls `EngineHost::step` at the fixed tick rate, renders at tick boundaries or intermediate sub-tick `alpha` via `EngineHost::render_frame_at` (`EngineHost::render` renders at `alpha = 1.0`), and presents the rendered output (`EngineHost::shown_frame()` for softbuffer, `EngineHost::presentation()` for wgpu, or raw `EngineHost::framebuffer`).
- **Tick scheduling** (`timestep.rs`): `FixedTimestep` schedules ticks at the game's configured frame rate (default 60, `DEFAULT_FPS` in `assets.rs`). It runs at most 5 catch-up ticks per wake-up (`MAX_CATCH_UP_TICKS`) and drops the rest of the backlog. The desktop and Android frontends drive it; `wolf-web` has its own tick scheduler (`crates/wolf-web/src/clock.rs`). Desktop defaults to `--tick-source auto` (`tick_source.rs`), locking to VSync via `vsync_steps.rs` when VSync waits on an integer-multiple display (and using the timer while the picture is still) or falling back to a 1 ms precision timer / `Mailbox` presentation.
- **Virtual File System (VFS):** Presents a game's `Data` tree through one interface.
  - Plain folders are served directly (`DirFiles`).
  - Container providers mount ZIP and `.wolf` archives, and 7z and RAR archives. ZIP is always built in. 7z and RAR are feature-gated (`archive-7z`, `archive-rar`): `wolf-desktop` and `wolf-android` re-declare both features and enable them by default, and `wolf-web` uses `wolf-host`'s defaults. Each package's `Cargo.toml` says how to build ZIP-only.
  - Library patches (native only, `Patches/<game>/<id>/`, ordered by `patches.txt`) layer over `Data` through `LayeredFiles`.
  - `archive_window.rs` caches decoded windows for solid 7z and RAR archives.
- **MIDI synthesis thread (native):** `rustysynth` SoundFont synthesis runs on a dedicated thread and feeds the audio callback through a block ring (`BlockRing`, `block_ring.rs`). The ring holds 3 blocks of 512 frames, which buffers about 35 ms at 44.1 kHz (`native_audio/midi.rs`). `wolf-web` synthesizes MIDI with `rustysynth` in its own audio module (`crates/wolf-web/src/audio.rs`).
- **Stream reopen supervisor** (`reopen.rs`): shared retry logic that reopens an audio stream after a route change or device removal (headphones, Bluetooth, USB), with growing retry delays. It is used by the AAudio stream (`wolf-android` re-exports it and adds the AAudio error-code mapping) and by the cpal stream (`crates/wolf-desktop/src/cpal_out.rs`).
- **Slint launcher & UI bridges (`wolf-host-ui` / `wolf-ui`):** `.slint` layouts live in `crates/wolf-ui/ui/` (`launcher/`, `settings/`, `hud/`, `editor/`), while `crates/wolf-host-ui/src/` holds the Rust bridges for the library launcher (`slint_launcher/`), in-game settings modal (`slint_overlay.rs`, `settings_overlay/`, `settings_session.rs`), live touch editor (`slint_editor.rs`), Quick Bar (`quick_bar.rs`), and developer HUD (`slint_hud.rs`), keeping `wolf-host` and `wolf-tools` free of `slint` and `wolf-ui`.

## Frontends

Platform-specific behavior (windowing, input, audio output, presentation) lives in the frontends. `wolf-host` provides the VFS and `EngineHost` to all three. The tick scheduler and native audio (cpal, AAudio, the MIDI thread) are shared by the desktop and Android frontends; `wolf-web` has its own tick scheduler and audio module. Paths below are in each crate's `src/` unless noted.

- **`wolf-desktop`:** winit window, wgpu surface with softbuffer fallback. `lib.rs` (`run`), `app/` (the window events in `input.rs`, the frame in `redraw.rs`), `wgpu_presenter.rs` and `cpal_out.rs`; `main.rs` is a thin binary shim.
- **`wolf-android`:** NativeActivity, touch tracking, AAudio output, wgpu with softbuffer fallback. `lib.rs` (entry), `presenter.rs` and `gpu.rs`, `aaudio_raw.rs` and `out_stream.rs`, `input.rs`.
- **`wolf-web`:** WebAssembly/WebGL2, HTTP Range streaming of remote ZIP archives, offline PWA, and a 2D canvas overlay. `lib.rs`, `presenter.rs`, `streaming.rs`, `overlay.rs`; the PWA files `sw.js` and `manifest.webmanifest` are in the crate root.

---

## Next Steps & Related Documentation

- **Crate Deep Dives:**
  - [wolf-parsers (Binary Formats & Parsers)](explanation/internals_parsers.md)
  - [wolf-core (Event VM & Simulation State)](explanation/internals_core.md)
  - [wolf-render (2D Rasterization & Compositing)](explanation/internals_render.md)
  - [wolf-host (Platform Abstraction Layer)](explanation/internals_host.md)
  - [wolf-web (Web Runtime & Clever Streaming)](explanation/internals_web.md)
- **High-Level Systems:** Explore [Architecture & Subsystems](architecture.md) and [Pipeline Data Flow](explanation/arch_pipeline.md).
- **Behavioral Semantics:** Read [Engine Execution Semantics](engine_semantics.md) and [Fixed Simulation Loop (60 UPS)](explanation/semantics_tick.md).
- **Contributing:** See the [Contributing Workflow](contributing_workflow.md).
