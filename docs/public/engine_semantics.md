# Engine Execution Semantics

EasyWolf replicates the exact behavioral quirks, timing invariants, and arithmetic semantics of the official WOLF RPG Editor runtime (`Game.exe`).

This document provides a holistic conceptual overview of the six core runtime behavioral domains. For detailed field-level specifications, timing graphs, and mathematical proofs, navigate to the dedicated deep-dive subsections.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#the-60-hz-frame-lifecycle">The 60 Hz Frame Lifecycle</a></li>
    <li><a href="#subsystem-directory">Subsystem Directory</a></li>
    <li><a href="#fixed-simulation-tick--60-ups">Fixed Simulation Tick (60 UPS)</a></li>
    <li><a href="#event-execution-model">Event Execution Model</a></li>
    <li><a href="#variable-arithmetic--prng">Variable Arithmetic &amp; PRNG</a></li>
    <li><a href="#tile-movement--collision-physics">Tile Movement &amp; Collision Physics</a></li>
    <li><a href="#compositing--picture-transform-engine">Compositing &amp; Picture Transform Engine</a></li>
    <li><a href="#audio-system--loop-points">Audio System &amp; Loop Points</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps &amp; Related Documentation</a></li>
  </ul>
</details>

---

## The 60 Hz Frame Lifecycle

Every frame in EasyWolf coordinates six discrete behavioral subsystems to advance simulation state and generate display/audio output without drift:

```mermaid
flowchart TD
    Clock["<b>1. Fixed Timestep (60 UPS)</b><br/>16.66ms deterministic tick · Spiral-of-death guard"]
    --> EventVM["<b>2. 6-Phase Event Pipeline</b><br/>Map actors & camera · Hero move · Main event · Parallel common · Input & routes · Pictures"]
    EventVM --> Physics["<b>3. Kinematics & Physics</b><br/>4 ticks/half-step · 8-dir slide with vertical priority · Step cancellation"]
    EventVM --> Arith["<b>4. Saturating Math & PRNG</b><br/>±2B bounds · Safe div-by-zero · MINSTD 16807 generator"]
    EventVM --> Render["<b>5. 7-Slot Compositing</b><br/>UnderneathAll to AfterWindows · Tone tint pass & quad pinning"]
    EventVM --> Audio["<b>6. Audio & MIDI Mixer</b><br/>PCM sample tags · ID3 ms loops · BlockRing synth · 0% vol default"]
```

---

## Subsystem Directory

<div class="arch-cards-row" style="margin: 16px 0 24px 0;">
  <a href="explanation/semantics_tick.html" class="arch-card">
    <span class="arch-crate-name">10.1 Fixed Simulation Tick</span>
    <span class="arch-crate-desc">60 UPS deterministic loop, Free-Running accumulator, and VSync pacing</span>
  </a>
  <a href="explanation/semantics_events.html" class="arch-card">
    <span class="arch-crate-name">10.2 Event Execution Model</span>
    <span class="arch-crate-desc">6-phase priority dispatch, fiber call stacks, and decision key consumption</span>
  </a>
  <a href="explanation/semantics_variables.html" class="arch-card">
    <span class="arch-crate-name">10.3 Variable Math &amp; PRNG</span>
    <span class="arch-crate-desc">32-bit saturating math, safe division-by-zero, and MINSTD 16807 PRNG</span>
  </a>
  <a href="explanation/semantics_physics.html" class="arch-card">
    <span class="arch-crate-name">10.4 Tile Physics &amp; Collisions</span>
    <span class="arch-crate-desc">4 ticks/half-step, 8-direction sliding with vertical priority, and cancellation</span>
  </a>
  <a href="explanation/semantics_compositing.html" class="arch-card">
    <span class="arch-crate-name">10.5 Compositing &amp; Transforms</span>
    <span class="arch-crate-desc">7-slot PictureSlot stack, tone channel formulas, and Layer 2 tint immunity</span>
  </a>
  <a href="explanation/semantics_audio.html" class="arch-card">
    <span class="arch-crate-name">10.6 Audio Loops &amp; MIDI</span>
    <span class="arch-crate-desc">Ogg PCM samples vs MP3 ms tags, BlockRing worker thread, and volume 0% fallback</span>
  </a>
</div>

---

## Fixed Simulation Tick (60 UPS)

The engine simulation operates on a deterministic 60 updates-per-second (UPS) fixed timestep:
- **Timer Resolution:** Exactly $16.6\bar{6}\text{ ms}$ per tick.
- **Pacing Invariant:** Hardware displays with high refresh rates lock presentation or pacing to 60 UPS. In free-running mode, accumulator lag is clamped to `MAX_CATCH_UP_TICKS = 5` ($83.33\text{ ms}$) to prevent the spiral of death. In VSync-locked mode (`VsyncSteps`), presentation and simulation ticks are locked to whole multiples $k$ of the display refresh rate without drift.

---

## Event Execution Model

Events on the active map and global common events are evaluated in a strict 6-phase priority pipeline every tick:

1. **Map Events &amp; Camera Shake:** System variable 13 is set; screen shake and zoom advance; map events update movement, forced routes, touch checks, and execute parallel map event pages in map order.
2. **Hero Movement:** The hero advances their movement step progress, followed by hero flash and shake animations.
3. **Main Event Thread:** The active foreground autorun or triggered event runs until yielding.
4. **Parallel Common Events:** Execute concurrently across all maps in list order.
5. **Routes &amp; Input Steering:** Routes assigned via Command 201 begin; the hero consumes directional steering; choice prompts and dialogue message windows consume decision key presses (the key that closes a window never leaks to the hero's action key).
6. **Pictures &amp; Screen Tones:** Picture transforms advance (a move started this tick takes its first step this tick); screen tones and flashes tick; Command 162 transitions countdown.

**Loading from an event.** Command 220 loads a save from the main event thread and from a parallel common event, and a load stops every parallel event queued after it in that tick. Only a parallel map event page refuses it (the command is skipped with a warning). A load of the map already shown rebuilds its events from their pages before the saved state goes over them, so nothing a route did to an event (opacity, sheet, erase) outlives the load.

**Character graphic variables.** Writing a string to field 9 of a character variable (`9100000 + 10 * event + 9` for a map event, `9180009` for the party leader, `9190009` for the running event) changes that character's sprite sheet, as a command 290 graphic change does.

---

## Variable Arithmetic &amp; PRNG

- **32-Bit Signed Integers:** All normal and spare variables (spanning indices `2_000_000` to `2_999_999` in memory, accessible via `\v[0]`..`\v[999999]`) and system variables are stored as signed 32-bit integers (`i32`).
- **Saturating Arithmetic:** Command 121 (variable operation) computes in 64 bits and saturates the results of `+`, `-` and `*` to $\pm 2{,}000{,}000{,}000$, so a result never wraps around the `i32` range. A per-operation clamp flag narrows the limit to $\pm 999{,}999$.
- **Division by Zero:** Command 121 maps division by 0 to division by 1 ($a / 0 = a / 1 = a$), preserving the dividend intact; modulo by 0 yields 0 ($a \bmod 0 = 0$). Database operations yielding division by zero skip assignment without panic.
- **MINSTD 16807 PRNG:** A single unified linear congruential generator (LCG) state:
  $$X_{n+1} = (X_n \times 16807) \bmod 2147483647$$
  is shared across event commands and variable random operations to maintain identical sequence reproducibility. Initialized with default ASCII seed `"WEOL"` (`0x5745_4F4C`), states exceeding `2,000,000,000` (`REJECTED_ABOVE = 2_000_000_000`) are stepped again, matching `Game.exe`'s generator loop.

---

## Tile Movement &amp; Collision Physics

- **Cadence &amp; Half-Tiles:** Standard walking movement at speed 3 progresses at a rate of 8 simulation ticks per tile (`DEFAULT_WALK_TICKS = 8`), which is **4 ticks per half-step**.
- **8-Direction Wall Sliding:** When diagonal movement is blocked along one axis by tile passability or event hitboxes, the movement vector decomposes into the unobstructed orthogonal axis (**vertical priority first**), while preserving the diagonal facing angle and reporting diagonal bump refuse.
- **Chained-Step Cancellation:** If steering input is released before an upcoming chained step begins (`is_unstarted_chained_step`), the step is canceled, preventing hero overshoot.

---

## Compositing &amp; Picture Transform Engine

- **7-Layer Stack (`PictureSlot`):** In WOLF RPG Ver 2, picture layers are strictly partitioned across 7 slots based on integer Picture ID ranges:
  - `UnderneathAll` (IDs $\le -400,000$): Under every map element, including the panorama (tinted by screen tone).
  - `AbovePanorama` (IDs $-399,999 \dots -300,000$): Over the panorama, under base tile layers.
  - `AboveBaseTiles` (IDs $-299,999 \dots -200,000$): Over base tiles, under characters and triangle ($\blacktriangle$) passability tiles.
  - `AboveCharacters` (IDs $-199,999 \dots -100,000$): Over characters and triangle tiles, under star ($\bigstar$) passability tiles.
  - `AboveStars` (IDs $-99,999 \dots -1$): Over star tiles, under the fog and screen color tone pass.
  - `AfterScene` (IDs $0 \dots 99,999$): Screen-space pictures over the fog, unaffected by screen tone (Layer 2 tint immunity).
  - `AfterWindows` (IDs $\ge 100,000$): Drawn over dialogue message windows and choice prompts (unaffected by screen tone).
  *(Legacy Ver 1 games use a two-slot model: `BehindGround` and `OverGround`).*
- **Transformations:** Supports rotation in tenths of a degree ($0.1^\circ$), scale (including negative scale mirroring), transparency, 7 anchor point alignments, and additive/subtractive color blending.
- **Tone Offsets:** Screen and picture color tones are calculated per channel:
  $$C_{\text{final}} = \frac{C_{\text{src}} \times (255 + \text{offset})}{255}$$
  clamped to the $[0, 255]$ range.

---

## Audio System &amp; Loop Points

- **MIDI Synthesis:** Synthesized in real-time via `rustysynth` using an embedded (`microGM`) or user-supplied SoundFont (`.sf2`) on a dedicated background audio synthesis thread (`BlockRing`).
- **Audio Loop Tags:** Ogg Vorbis and MP3 (`ID3v2`) tracks containing `LOOPSTART=` (or `LOOP_START=`) and `LOOPLENGTH=` (or `LOOP_LENGTH=`) tags loop seamlessly without clicking or gap latency:
  - In Ogg Vorbis files, loop points are measured in **PCM sample frames** within the first 1024 bytes of the stream (`OGG_TAG_WINDOW = 1024`).
  - In MP3 ID3v2 metadata tags, loop points are measured in **milliseconds** (scanned across the tag window for `loopstart=` and `looplength=`).
- **Volume Normalization &amp; Gain Curve:** Command 140 defaults 0% volume to 100% when `zero_volume_is_full` is enabled (`Game.dat` settings byte 39, enabled by default in legacy titles), while System Variable 95 (`bgm_volume_percent`) and database sound lists unconditionally substitute 100%. Audio playback applies DxLib's non-linear gain curve ($gain = \sqrt{\text{volume}/100}$) so quiet sounds remain audible.

---

## Next Steps &amp; Related Documentation

- **Crate Architecture:** Read [Codebase Architecture &amp; Internals](codebase_internals.md) for module boundaries.
- **Binary Schemas:** View [Map Format Specification](reference/formats_maps.md) and [Save State Format](reference/formats_saves.md).
- **Practical Guides:** Follow [Implementing VM Opcodes](guides/contrib_opcodes.md) to implement or debug event bytecode instructions.
- **Diagnostics:** Learn how to monitor live tick metrics in [Diagnostics HUD &amp; Telemetry](reference/diagnostics_hud.md).
