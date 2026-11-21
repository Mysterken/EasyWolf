# wolf-core: Event VM & Simulation Architecture

Technical breakdown of the `wolf-core` crate: the Event VM interpreter, `EventRunner` tick orchestrator, `EventWorld` state hierarchy, variable memory scoping, and kinematic collision physics.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#crate-responsibilities--isolation-boundary">Crate Responsibilities & Isolation Boundary</a></li>
    <li><a href="#the-simulation-state-hierarchy">The Simulation State Hierarchy</a></li>
    <li><a href="#the-6-phase-simulation-tick-pipeline">The 6-Phase Simulation Tick Pipeline</a></li>
    <li><a href="#the-event-interpreter--bytecode-vm">The Event Interpreter & Bytecode VM</a></li>
    <li><a href="#variable-registers--scope-resolution">Variable Registers & Scope Resolution</a></li>
    <li><a href="#kinematic-movement--collision-mechanics">Kinematic Movement & Collision Mechanics</a></li>
    <li><a href="#multi-era-save-serialization">Multi-Era Save Serialization</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps & Related Documentation</a></li>
  </ul>
</details>

---

## Crate Responsibilities & Isolation Boundary

`wolf-core` serves as the platform-agnostic simulation heart of EasyWolf. It contains zero operating system dependencies, never reads a system wall clock, and performs no direct hardware I/O (no audio hardware calls, window handles, or disk access).

Instead, the host crate (`wolf-host`) drives `wolf-core` discretely by passing immutable input states and stepping the simulation one tick at a time:

```mermaid
flowchart LR
    Host["wolf-host<br><b>Tick Scheduler & VFS</b>"] -->|"Discrete Tick (Input Snapshot)"| Runner["wolf-core<br><b>EventRunner Simulation</b>"]
    Runner -->|"World State & Draw Commands"| Render["wolf-render<br><b>Software Rasterizer</b>"]
    Runner -->|"MIDI & Sound Events"| Audio["wolf-host<br><b>Native Audio Mixer</b>"]
```

### Core Invariants
- **Strict Determinism:** Given the same initial save state, seed, and input event sequence, `wolf-core` executes identically across `x86_64`, `aarch64`, and `wasm32`.
- **Steady-State Zero Allocations:** The hot gameplay loop executes without heap allocations during normal simulation ticks.
- **Zero OS Leakage:** Prohibits `std::os`, windowing types, and file descriptors.

---

## The Simulation State Hierarchy

All mutable simulation state is cleanly organized into three decoupled structures managed by `EventRunner`:

```mermaid
classDiagram
    class EventRunner {
        +EventInterpreter interpreter
        +EventWorld world
        +EventActor hero
        +Vec~EventActor~ actors
        +ParallelCommonEvents parallel
        +ParallelMapEvents parallel_events
        +TickScratch scratch
        +tick(player, host)
    }
    class EventWorld {
        +VariableStore variables
        +CommonSelves common_selves
        +Pictures pictures
        +Databases databases
        +ScreenTone screen_tone
        +MapZoom map_zoom
        +ScreenShake screen_shake
        +ScreenTransition screen_transition
        +ScreenScroll screen_scroll
        +Party party
        +Vec~AudioRequest~ audio_requests
    }
    class EventInterpreter {
        +Option~RunningEvent~ running
        +resume(input, world)
    }
    EventRunner *-- EventInterpreter
    EventRunner *-- EventWorld
```

1. **`EventRunner` (Simulation Coordinator):**
   - Coordinates the 6-phase tick sequence.
   - Manages map event actors, hero kinematics, and parallel fibers.
   - Buffers unsupported opcodes without crashing, allowing graceful recovery on custom game commands.

2. **`EventWorld` (Shared World Model):**
   - Centralizes all persistent and transient state modified by event opcodes.
   - Contains variable registers (`VariableStore`), picture display tables (`Pictures`), database matrices (`Databases`), party members, screen tint/flash tones, and pending audio playback requests.

3. **`EventInterpreter` (Bytecode Virtual Machine):**
   - Manages running event state (`Option<RunningEvent>`), executing instruction streams until completion, prompt, or yield.

---

## The 6-Phase Simulation Tick Pipeline

Every discrete 60 Hz simulation tick follows a strict, non-overlapping 6-phase execution pipeline that replicates the exact timing quirks of official WOLF RPG Editor `Game.exe`:

```mermaid
flowchart TD
    P1["Phase 1: Map Events & Camera Shake<br>Update NPC move routes, autonomous timers, and screen shake"]
    --> P2["Phase 2: Hero Movement & Collisions<br>Step player movement progress (4 ticks/half-step); slide along walls"]
    --> P3["Phase 3: Main Interpreter Thread<br>Execute autorun/triggered events until a yield command is met"]
    --> P4["Phase 4: Parallel Common Events<br>Advance background common event fibers in ascending ID order"]
    --> P5["Phase 5: Autonomous Move Routes & Input<br>Consume key input; choice/message windows swallow decision keys"]
    --> P6["Phase 6: Picture Transforms & Screen Tones<br>Advance interpolation curves; tick screen flashes and wipe countdowns"]
```

1. **Phase 1 (Map Events & Camera):** Advances camera shaking, screen zoom lerps, and updates map event actors in map order.
2. **Phase 2 (Hero Movement):** Evaluates player movement progress, walking animation frame cycles, and hero flash timers.
3. **Phase 3 (Main Event Thread):** Steps the primary foreground event thread (e.g. dialogue cutscene or interact trigger). Instructions execute sequentially until a yield condition occurs (e.g. `Wait`, `Show Message`, or `Move Route Completion`).
4. **Phase 4 (Parallel Common Events):** Concurrently evaluates active parallel common events across all maps.
5. **Phase 5 (Routes & Steering):** Consumes steering input for unstarted movement steps; active message and choice prompts swallow confirmation keys so they do not inadvertently trigger map actors.
6. **Phase 6 (Pictures & Tones):** Picture movements scheduled this tick take their first step immediately; screen tone offsets advance toward target tints.

---

## The Event Interpreter & Bytecode VM

Command execution lives in `crates/wolf-core/src/interpreter/mod.rs`. The VM evaluates decoded `EventCommand` streams via pattern-matched opcode dispatch:

- **Runaway Loop Protection:** The engine clamps single-slice execution to `MAX_COMMANDS_PER_RESUME = 100_000` commands per call, with a cumulative frame guard of `FRAME_COMMAND_LIMIT = 5_000_000` bytecode commands per tick. This prevents infinite loops (`While 1 == 1`) from hanging the host application thread.
- **Hierarchical Call Stack:** When an event calls a common event via Opcode 210, the VM pushes a new `Frame` (`RunningEvent.frames`):
  ```rust
  struct Frame {
      commands: Rc<Vec<EventCommand>>,
      pc: usize,
      loops: Vec<OpenLoop>,
      returns: Option<(usize, i32)>,
      common_event: Option<u32>,
  }
  ```
  Common self variables are stored on `EventWorld.common_selves`, while each stack frame tracks its own open loop blocks (`OpenLoop`) and return PC offset.
- **Specialized Opcode Modules:**
  - `opcodes_control.rs`: Loops, breaks, subroutine jumps, and string condition trees.
  - `opcodes_variable.rs`: 64-bit arithmetic operations (121), string manipulation (122), and key-input buffers (123).
  - `opcodes_database.rs`: Multi-dimensional database queries (250), CSV parsing (251), dynamic rows (252), and temporary database row/column operations (257).
  - `opcodes_display.rs`: Message layout, choice menus, screen tones, and map zooming.
  - `opcodes_picture.rs`: Picture allocation, transformation, and 4-corner quad pinning.
  - `opcodes_audio.rs`: Sound effect playback, BGM track changes, and volume fading.

---

## Variable Registers & Scope Resolution

WOLF RPG Editor abstracts all data storage through numeric references. `wolf-core` resolves variable references via `VarRef` and `EventScope`:

### Register Bank Addressing

| Numeric Range | Scope | Type | Semantics |
| :--- | :--- | :--- | :--- |
| `0 ..= 999,999` | Literal Constant | `i32` | Evaluated directly as a literal signed integer value. |
| `1,000,000 ..= 1,099,999` | Map Event Self Variable | `i32` | Self variable `0..10` of any map event (`1,000,000 + 10 * event + slot`). |
| `1,100,000 ..= 1,100,009` | Active Event Self Variable | `i32` | Self variable `Self[0..9]` of the currently executing map event. |
| `1,600,000 ..= 1,600,099` | Common Self Variable | `i32` | Common self variable `C[0..99]` of the currently executing common event. |
| `2,000,000 ..= 2,009,999` | Global Integer Variable | `i32` | Normal persistent game variables `V[0..9999]`. |
| `9,000,000 ..= 9,000,099` | System Register | `i32` | Built-in telemetry: `Sys[1]` Play Time, `Sys[2]` Gold, `Sys[5]` Width. |
| `15,000,000 ..` | Other Common Self | `i32` | Common self variable of any common event (`15,000,000 + 100 * event + slot`). |

*(Variable indirection is evaluated dynamically via operand bit flags such as `variable_flags::DEST_INDIRECT` and `variable_flags::A_INDIRECT`, rather than dedicated static address ranges).*

<div id="var-resolver-widget" class="internals-widget-container">
  <div class="internals-widget-header">
    <div class="internals-widget-title">
      <span>🔢 Interactive Variable Address &amp; Scope Resolver</span>
      <span class="widget-badge">VM MEMORY MAP</span>
    </div>
  </div>
  <div class="var-resolver-input-row">
    <input type="text" class="var-addr-input" value="1100004" placeholder="Enter variable address (e.g. 1100004, 2000500)..." />
  </div>
  <div class="var-preset-pills">
    <span style="font-size: 11px; color: #94a3b8; margin-right: 6px; align-self: center;">Quick Presets:</span>
    <button class="var-preset-btn" data-val="0">0 (Literal)</button>
    <button class="var-preset-btn" data-val="1000015">1,000,015 (Map Ev 1 Self[5])</button>
    <button class="var-preset-btn" data-val="1100004">1,100,004 (This Self[4])</button>
    <button class="var-preset-btn" data-val="1600042">1,600,042 (Common Self[42])</button>
    <button class="var-preset-btn" data-val="2000500">2,000,500 (Global V[500])</button>
    <button class="var-preset-btn" data-val="9000001">9,000,001 (Sys[1] Play Time)</button>
    <button class="var-preset-btn" data-val="15003504">15,003,504 (Common 35 Self[4])</button>
  </div>
  <div class="var-result-card">
    <div class="var-result-badge this-self">Active Event Self Variable</div>
    <div class="archive-detail-grid">
      <div class="archive-detail-metric">
        <div class="metric-label">Memory Scope</div>
        <div class="metric-val var-metric-scope">Active Event Self Variable</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Target Entity &amp; Slot</div>
        <div class="metric-val var-metric-target" style="color: #38bdf8;">Current Executing Event → Self[4]</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Value Clamping</div>
        <div class="metric-val var-metric-clamp">±2,000,000,000 (VARIABLE_LIMIT)</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Persistence in Save State</div>
        <div class="metric-val var-metric-save" style="color: #34d399;">Included in .sav</div>
      </div>
    </div>
    <div style="font-size: 12px; color: var(--fg); padding-top: 8px; border-top: 1px dashed rgba(128,128,128,0.2);">
      <strong style="color: #ff7043;">Engine Storage:</strong> <code class="var-metric-rust" style="font-size: 11.5px;">EventRunner.actors (Current Event Context)</code>
    </div>
  </div>
</div>

### Arithmetic Invariants
- **64-bit Saturating Math:** Arithmetic is evaluated in 64 bits and clamped to `±2,000,000,000` (`VARIABLE_LIMIT`). If the operation clamp flag is set, results clamp to `±999,999` (`VARIABLE_CLAMP_LIMIT`).
- **Division Safety:** Division by zero returns the dividend unaltered ($a / 0 = a$), preserving variable state without raising panics; modulo by zero evaluates to $0$.
- **Unified MINSTD 16807 PRNG:** Random operations share an identical linear congruential generator:
  $$X_{n+1} = (X_n \times 16807) \bmod 2147483647$$
  Any generated value $> 2{,}000{,}000{,}000$ steps again immediately, matching `Game.exe`'s event sequence reproducibility.

---

## Kinematic Movement & Collision Mechanics

Movement and pathing in `player.rs` and `collision.rs` follow strict half-tile grid rules:

1. **Step Cadence:**
   - Walking speed 3 progresses at 8 ticks per tile, or **4 ticks per half-step**.
   - Half-tile coordinate tracking allows actors to smoothly navigate narrow passages without clipping corners.

2. **8-Direction Wall Sliding:**
   - When moving diagonally (e.g. `UpLeft`) into a wall, the engine decomposes the movement vector into orthogonal axes.
   - **Vertical Priority:** If both diagonal components cannot proceed, the vertical direction (`Up`) is tested first, followed by the horizontal direction (`Left`). With 8-direction sheets, facing remains diagonal during the slide; with 4-direction sheets, diagonal steps resolve to a cardinal facing (`horizontal` if currently facing `horizontal.opposite()`, else `vertical`).

3. **Chained-Step Cancellation:**
   - When a player reaches a tile boundary with no directional key held, any pending chained step is canceled immediately (`cancel_unstarted_chained_step`), preventing overshoot.

---

## Multi-Era Save Serialization

Save states serialize all mutable simulation records into binary streams (`save.rs`). The format evolves across four distinct eras detected via magic headers:

- `Version200` (WOLF 2.00–2.10 Classic)
- `Version224` (WOLF 2.24 Mid-Era)
- `Version300` (WOLF 3.00 Shift-JIS)
- `Version300Utf8` (WOLF 3.00+ Modern UTF-8)

`wolf-core` deserializes map event states, actor positions, variable banks, and parallel runner queues into memory with automatic forward migration.

---

## Next Steps & Related Documentation

- **Observable Behavior:** Consult [Engine Execution Semantics](../engine_semantics.md) for timing, picture layers, and audio looping.
- **Binary Schemas:** View [Save State Binary Format](../reference/formats_saves.md) and [Map Binary Format](../reference/formats_maps.md).
- **Contributing:** Follow [Implementing VM Opcodes](../../guides/contrib_opcodes.md) to add or debug engine bytecode instructions.
