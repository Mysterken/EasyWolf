# Diagnostics HUD & Telemetry Reference

An exhaustive technical reference for the real-time telemetry overlay, memory tracking, variable inspector, and scene-graph debugger embedded inside the EasyWolf engine runtime.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#hud-activation--hotkeys">HUD Activation & Hotkeys</a></li>
    <li><a href="#interactive-hud-simulator">Interactive HUD Simulator</a></li>
    <li><a href="#tab-1--engine-telemetry--pacing">Tab 1: Engine Telemetry & Pacing</a></li>
    <li><a href="#tab-2--pictures-inspector--z-order">Tab 2: Pictures Inspector & Z-Order</a></li>
    <li><a href="#tab-3--variables--switches--registers">Tab 3: Variables, Switches & Registers</a></li>
    <li><a href="#tab-4--audio-mixer--soundfonts">Tab 4: Audio Mixer & SoundFonts</a></li>
    <li><a href="#tab-5--events--interpreter-subroutines">Tab 5: Events & Interpreter Subroutines</a></li>
    <li><a href="#diagnostic-architecture--developer-tools">Diagnostic Architecture & Developer Tools</a></li>
  </ul>
</details>

---

## HUD Activation & Hotkeys

The Diagnostics HUD is compiled into all build profiles (both debug and release) across desktop, web, and mobile targets. It provides live introspection with zero performance degradation when hidden:

### Desktop & Web Keyboard Shortcuts

| Hotkey | Desktop (`wolf-desktop`) | Web (`wolf-web`) | Action / Description |
| :--- | :--- | :--- | :--- |
| <kbd>F1</kbd> / <kbd>F8</kbd> | **Engine Tab** | **Engine Tab** | Toggles the HUD on the main performance and simulation monitor. |
| <kbd>F3</kbd> | **Engine Tab** | **Pictures Tab** | Opens the debug window on desktop; pictures tab on web. |
| <kbd>F7</kbd> | **Pictures Tab** | *(Unbound)* | Opens the HUD directly on the compositing picture inspector. |
| <kbd>F9</kbd> | **Variables Tab** | **Variables Tab** | Opens the HUD directly on the variable and switch explorer. |
| <kbd>F4</kbd> | *Change Window Size* | **Variables Tab** | On desktop: cycles window scale (1x/2x/3x); on web: variables tab. |
| <kbd>Tab</kbd> / <kbd>Shift</kbd>+<kbd>Tab</kbd> | **Cycle Tabs** | **Cycle Tabs** | Steps forward (`Engine` → `Pictures` → `Variables` → `Audio` → `Events` → `None`) or in reverse. |
| <kbd>▲</kbd> / <kbd>▼</kbd> | **Scroll** | **Scroll** | Vertically scrolls long lists in the open tab. |
| <kbd>◄</kbd> / <kbd>►</kbd> | **Page Navigation** | **Page Navigation** | Navigates pages in the Variables tab (`Page 1/500`). |
| <kbd>Esc</kbd> / Close `[X]` | **Dismiss** | **Dismiss** | Closes the Diagnostics HUD. |
| <kbd>F2</kbd> | **Settings Modal** | **Settings Modal** | Opens the in-game Settings Modal (HUD mode and developer overlay toggles). |
| <kbd>F12</kbd> | **Return to Title** | **Return to Title** | Soft reset to title screen (`SYSTEM_RESET_HISTORY = 1`). Not a HUD key. |
| <kbd>F6</kbd> / <kbd>.</kbd> | **Pause / Frame Step** | *(Unbound)* | Developer Mode: pauses the simulation (`[PAUSED]` in the title); <kbd>.</kbd> runs one tick per press while paused. |
| <kbd>Shift</kbd>+<kbd>F6</kbd> | **Quick Save State** | *(Unbound)* | Developer Mode: writes `quicksave.ewstate` beside the logs; the title flashes `[STATE SAVED]`. Does not pause. |
| <kbd>Shift</kbd>+<kbd>F7</kbd> | **Quick Load State** | *(Unbound)* | Developer Mode: restores `quicksave.ewstate` (`[STATE LOADED]`, or `[STATE LOAD FAILED]` when it is missing or from another game). Does not open the Pictures tab. |
| <kbd>F10</kbd> | **Bug Bundle** | *(Unbound)* | Developer Mode: saves `easywolf-bug-<game>-<YYYYMMDD-HHMMSS>.ewbug.zip` beside the logs and copies its path to the clipboard (`[BUG BUNDLE SAVED]`). |

### Mobile & Touchscreen Gestures

| Gesture | Action |
| :--- | :--- |
| **Three-Finger Simultaneous Tap** | Opens the HUD, cycles to the next tab, or dismisses the overlay. |
| **Edge Swipe / Back Button** | Opens the in-game Settings Drawer (which includes HUD toggles). |
| **Touch Drag** | Smoothly scrolls lists and pans telemetry metrics. |

---

## Interactive HUD Simulator

An authentic in-browser recreation of the Slint-based in-game Developer Diagnostics HUD (`crates/wolf-ui/ui/hud/diagnostic.slint` and `perf_pill.slint`). Use the tabs (Engine, Pictures, Variables, Audio, Events) to inspect live pacing telemetry, picture compositing layers, variable registers, audio mixer state, and map actors. Hover over any telemetry field for micro-tooltips, or review the synchronized companion reference docked below:

<div class="slint-hud-backdrop" id="diagnostics-hud-simulator">
<div class="slint-perf-pill" data-role="hud-perf-pill" style="display: none; cursor: pointer; margin-bottom: 10px;">
<span class="slint-perf-headline" data-role="pill-fps">43.2 FPS</span>
<span class="slint-perf-detail" data-role="pill-detail">tick: 0.1ms | draw: 5.6ms | RAM: 402MB (Click to open Diagnostics HUD)</span>
</div>
<div class="slint-hud-card" data-role="hud-card-body">
<div class="slint-header-row">
<span class="slint-title">EASYWOLF DEVELOPER DIAGNOSTICS</span>
<button class="slint-chip chip-btn" data-role="hud-toggle-run" style="width: 56px;">Close</button>
</div>
<!-- Slint Tab Chips -->
<div class="slint-tabs-row">
<button class="slint-chip slint-tab-chip active" data-panel="slint-panel-engine">Engine</button>
<button class="slint-chip slint-tab-chip" data-panel="slint-panel-pictures">Pictures</button>
<button class="slint-chip slint-tab-chip" data-panel="slint-panel-variables">Variables</button>
<button class="slint-chip slint-tab-chip" data-panel="slint-panel-audio">Audio</button>
<button class="slint-chip slint-tab-chip" data-panel="slint-panel-events">Events</button>
</div>
<!-- Slint Pager Row (shown only on Variables tab) -->
<div class="slint-pager-row" data-role="slint-pager-row" style="display: none; align-items: center; gap: 8px; margin-bottom: 8px;">
<button class="slint-chip chip-btn" data-role="var-prev-page" style="width: 36px; padding: 0;">&lt;</button>
<span class="slint-tone-val" data-role="var-page-chip" style="font-size: 12px; font-weight: 700;">Page 1/500</span>
<button class="slint-chip chip-btn" data-role="var-next-page" style="width: 36px; padding: 0;">&gt;</button>
</div>
<!-- Panel 1: Engine -->
<div class="slint-hud-panel active" id="slint-panel-engine">
<div class="slint-tile">
<div class="slint-tile-title">Performance</div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Target 60 Hz display refresh presentation rate. In-game screenshot capture: 43.2 FPS.">FPS:</span> <span class="slint-tone-val" data-role="hud-engine-fps">43.2</span>&nbsp;&nbsp;<span class="slint-tone-label hud-tooltip" data-tooltip="Time spent executing VM bytecode, collision physics, and actor movement updates (&lt;2000us nominal).">tick:</span> <span class="slint-tone-val" data-role="hud-tick-time">73us</span>&nbsp;&nbsp;<span class="slint-tone-label hud-tooltip" data-tooltip="Time spent submitting draw calls and rasterizing framebuffers (&lt;1500us nominal).">draw:</span> <span class="slint-tone-val" data-role="hud-draw-time">5617us</span>&nbsp;&nbsp;<span class="slint-tone-label hud-tooltip" data-tooltip="Cumulative 60 Hz simulation updates executed since boot.">Ticks:</span> <span class="slint-tone-val" data-role="hud-ticks">14317</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="95th-percentile swapchain presentation latency with late and catch-up burst counters.">Pacing:</span> present p95: <span class="slint-tone-val">103.0ms</span>&nbsp;&nbsp;late&gt;1ms: <span class="slint-tone-val">1174</span>&nbsp;&nbsp;late&gt;4ms: <span class="slint-tone-val">1161</span>&nbsp;&nbsp;double: <span class="slint-tone-val">230</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Resident Set Size (RSS) physical RAM mapped vs peak lifetime High-Water Mark (HWM).">Mem:</span> RSS <span class="slint-tone-val">402M</span>&nbsp;&nbsp;HWM <span class="slint-tone-val">454M</span> | <span class="slint-tone-label hud-tooltip" data-tooltip="Decoded GPU texture cache vs budget (default 384 MB). Evicted: count of textures evicted when budget exceeded.">Textures:</span> <span class="slint-tone-val">10.8M/384.0M</span> (&nbsp;&nbsp;0 evicted) | <span class="slint-tone-label hud-tooltip" data-tooltip="Rasterized font glyphs cached in texture atlas.">Glyphs:</span> <span class="slint-tone-val">41</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="CPAL low-latency hardware audio output delay and buffer health counters.">Audio Latency:</span> <span class="slint-tone-val">13.6 ms</span> (buf <span class="slint-tone-val">4.0 ms</span>, 48000 Hz, xruns <span class="slint-tone-val">124</span>, reopens <span class="slint-tone-val">0</span>)</div>
</div>
<div class="slint-tile">
<div class="slint-tile-title">World &amp; Camera</div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Active Map ID, tile dimensions (Width x Height), tile pixel size, and active event actors.">Map:</span> ID <span class="slint-tone-val">4</span>&nbsp;&nbsp;Size: <span class="slint-tone-val">20x15</span>&nbsp;&nbsp;TileSize: <span class="slint-tone-val">32px</span>&nbsp;&nbsp;Events: <span class="slint-tone-val">24</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Tri-coordinate tracking: Tile (32px map grid), Half-tile (16px steps for 8-dir movement), and Pixel (smooth lerp).">Hero:</span> Tile <span class="slint-tone-val">(8, 7)</span>&nbsp;&nbsp;Half <span class="slint-tone-val">(16, 14)</span>&nbsp;&nbsp;Pixel <span class="slint-tone-val">(256, 224)</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Facing direction (Down, Left, Right, Up), movement state, step pacing, and No-Clip status.">Facing:</span> <span class="slint-tone-val">Up</span>&nbsp;&nbsp;Moving: <span class="slint-tone-val">no</span>&nbsp;&nbsp;Speed: <span class="slint-tone-val">8 ticks/step</span>&nbsp;&nbsp;No-Clip: <span class="slint-tone-val">OFF</span></div>
</div>
<div class="slint-tile">
<div class="slint-tile-title">Interpreters</div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Main thread interpreter execution state: Idle, Running, or Yielded waiting on timer.">Main:</span> <span class="slint-tone-good">Idle</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Active concurrent parallel common events executing on background fibers with active event IDs.">Parallel Common Events:</span> <span class="slint-tone-val">2 active (38, 47)</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Active concurrent parallel map events executing on background fibers.">Parallel Map Events:</span> <span class="slint-tone-val">0 active</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Runaway loop prevention: engine executes up to 5,000,000 commands/tick before yielding.">Commands executed:</span> <span class="slint-tone-val">117 (limit 5000000 per tick) [total: 206]</span></div>
</div>
<div class="slint-tile">
<div class="slint-tile-title">Diagnostics</div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Subsystem assertion and runtime fault counter (nominal 0).">Faults:</span> <span class="slint-tone-val">0</span></div>
</div>
</div>
<!-- Panel 2: Pictures -->
<div class="slint-hud-panel" id="slint-panel-pictures">
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Total count of active allocated picture display slots.">Active Pictures:</span> <span class="slint-tone-val">1</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Resident Set Size (RSS) and peak lifetime High-Water Mark (HWM).">Mem:</span> RSS <span class="slint-tone-val">402M</span>&nbsp;&nbsp;HWM <span class="slint-tone-val">454M</span> | <span class="slint-tone-label hud-tooltip" data-tooltip="Decoded GPU texture cache vs 384 MB budget.">Textures:</span> <span class="slint-tone-val">10.8M/384.0M</span> (&nbsp;&nbsp;0 evicted) | <span class="slint-tone-label hud-tooltip" data-tooltip="Cached typography glyphs.">Glyphs:</span> <span class="slint-tone-val">41</span></div>
<div style="margin-top: 10px; overflow-x: auto;">
<div class="slint-row-view" style="font-weight: 700; color: #facc15; white-space: pre; font-family: monospace;">
<span style="display: inline-block; width: 42px;" class="hud-tooltip" data-tooltip="Picture ID allocated (-9999 to 9999). Negative IDs indicate transient engine UI.">ID</span><span style="display: inline-block; width: 56px;" class="hud-tooltip" data-tooltip="Z-order compositing depth: higher values render in front.">Z</span><span style="display: inline-block; width: 63px;" class="hud-tooltip" data-tooltip="Representation type: File (texture), Text (typography), Window (dialog skin).">Type</span><span style="display: inline-block; width: 112px;" class="hud-tooltip" data-tooltip="Screen coordinates (X, Y) relative to active framebuffer.">Position</span><span style="display: inline-block; width: 98px;" class="hud-tooltip" data-tooltip="Pixel dimensions WxH as decoded into texture memory.">Size</span><span style="display: inline-block; width: 84px;" class="hud-tooltip" data-tooltip="Zoom percentage scale multipliers WxH%.">Scale</span><span style="display: inline-block; width: 49px;" class="hud-tooltip" data-tooltip="Opacity byte from 0 (transparent) to 255 (opaque).">Alpha</span><span style="display: inline-block; width: 70px;" class="hud-tooltip" data-tooltip="Origin anchor for position and zoom scaling.">Anchor</span><span class="hud-tooltip" data-tooltip="Decoded asset path, rendered text string, or window skin reference.">Source/Text</span>
</div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;">
<span style="display: inline-block; width: 42px;">500</span><span style="display: inline-block; width: 56px;">0</span><span style="display: inline-block; width: 63px;">File</span><span style="display: inline-block; width: 112px;">(272, 246)</span><span style="display: inline-block; width: 98px;">1815x1386</span><span style="display: inline-block; width: 84px;">75x75%</span><span style="display: inline-block; width: 49%;">255</span><span style="display: inline-block; width: 70px;">Center</span><span>Fog/  2.png</span>
</div>
</div>
</div>
<!-- Panel 3: Variables -->
<div class="slint-hud-panel" id="slint-panel-variables">
<div class="slint-row-view" style="color: #facc15; font-weight: 700; margin-bottom: 6px;" data-role="var-title-display">Variables (page 1/500)</div>
<div class="slint-row-view" style="color: #94a3b8; font-size: 11px; font-weight: 700;">V</div>
<div data-role="hud-var-v-grid" style="display: grid; grid-template-columns: repeat(4, 1fr); gap: 2px 8px; font-family: monospace; font-size: 11.5px; margin-bottom: 8px;"></div>
<div class="slint-row-view" style="color: #94a3b8; font-size: 11px; font-weight: 700;">Sys</div>
<div data-role="hud-var-sys-grid" style="display: grid; grid-template-columns: repeat(4, 1fr); gap: 2px 8px; font-family: monospace; font-size: 11.5px; margin-bottom: 8px;"></div>
<div class="slint-row-view" style="color: #94a3b8; font-size: 11px; font-weight: 700;">S</div>
<div data-role="hud-var-s-list" style="display: flex; flex-direction: column; gap: 2px; font-family: monospace; font-size: 11.5px; margin-bottom: 8px;"></div>
<div class="slint-row-view" style="color: #94a3b8; font-size: 11px; font-weight: 700;">C (common event 38)</div>
<div data-role="hud-var-c-grid" style="display: grid; grid-template-columns: repeat(4, 1fr); gap: 2px 8px; font-family: monospace; font-size: 11.5px;"></div>
</div>
<!-- Panel 4: Audio -->
<div class="slint-hud-panel" id="slint-panel-audio">
<div class="slint-row-view" style="color: #facc15; font-weight: 700;">Audio Mixer</div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Active background music file path, volume, and playback pitch.">BGM:</span> <span class="slint-tone-val">None</span></div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Active ambient background sound on channel 0.">BGS (ch 0):</span> <span class="slint-tone-val">None</span></div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Active sound effect voice allocations in audio mixer pool.">SE Voices:</span> <span class="slint-tone-val">0</span></div>
<div class="slint-row-view" style="color: #facc15; font-weight: 700; margin-top: 10px;">Volume</div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Master global volume multiplier.">Master:</span> <span class="slint-tone-val">100%</span>&nbsp;&nbsp;<span class="slint-tone-label hud-tooltip" data-tooltip="Background music global volume multiplier.">BGM:</span> <span class="slint-tone-val">100%</span>&nbsp;&nbsp;<span class="slint-tone-label hud-tooltip" data-tooltip="Sound effect global volume multiplier.">SE:</span> <span class="slint-tone-val">100%</span></div>
<div class="slint-row-view" style="color: #facc15; font-weight: 700; margin-top: 10px;">MIDI</div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Active General MIDI sound bank (.sf2) utilized by rustysynth.">SoundFont:</span> <span class="slint-tone-val">Built-in</span></div>
<div class="slint-row-view" style="color: #facc15; font-weight: 700; margin-top: 10px;">Stream &amp; Latency</div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Low-latency hardware audio output delay and buffer duration.">Audio Delay:</span> <span class="slint-tone-val">13.2 ms (buffer 4.0 ms)</span></div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Low-latency audio engine execution mode.">Performance Mode:</span> <span class="slint-tone-val">LowLatency</span></div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Output audio stream sample rate, hardware burst frames, and ring buffer size.">Stream Format:</span> <span class="slint-tone-val">48000 Hz · burst 96f · buf 192f</span></div>
<div class="slint-row-view" style="padding-left: 14px;"><span class="slint-tone-label hud-tooltip" data-tooltip="Buffer underrun counter and hardware device reopening count.">Stream Health:</span> <span class="slint-tone-val">xruns: 124 · reopens: 0</span></div>
</div>
<!-- Panel 5: Events -->
<div class="slint-hud-panel" id="slint-panel-events">
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Current map ID and count of active map event actors.">Map:</span> ID <span class="slint-tone-val">4</span>&nbsp;&nbsp;<span class="slint-tone-label hud-tooltip" data-tooltip="Total event actors instantiated on the map.">Event actors:</span> <span class="slint-tone-val">24</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Main thread interpreter execution status: Idle, Running, or Yielded.">Main:</span> <span class="slint-tone-good">Idle</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Active concurrent parallel common events executing on background fibers with active IDs.">Parallel Common Events:</span> <span class="slint-tone-val">2 active (38, 47)</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Active concurrent parallel map events executing on background fibers.">Parallel Map Events:</span> <span class="slint-tone-val">0 active</span></div>
<div class="slint-row-view"><span class="slint-tone-label hud-tooltip" data-tooltip="Runaway loop prevention: engine executes up to 5,000,000 commands/tick before yielding.">Commands executed:</span> <span class="slint-tone-val">117 (limit 5000000 per tick) [total: 206]</span></div>
<div style="margin-top: 10px; overflow-x: auto; max-height: 260px; overflow-y: auto;">
<div class="slint-row-view" style="font-weight: 700; color: #facc15; white-space: pre; font-family: monospace; position: sticky; top: 0; background: #101824f5; z-index: 10;">
<span style="display: inline-block; width: 48px;" class="hud-tooltip" data-tooltip="Actor identifier: Hero indicates player hero; >=0 indicates map event.">ID</span><span style="display: inline-block; width: 84px;" class="hud-tooltip" data-tooltip="Current (X, Y) grid tile position on active map.">Tile</span><span style="display: inline-block; width: 64px;" class="hud-tooltip" data-tooltip="Direction actor is currently facing (Down, Left, Right, Up).">Facing</span><span style="display: inline-block; width: 48px;" class="hud-tooltip" data-tooltip="Active event page resolved from page condition switches.">Page</span><span style="display: inline-block; width: 48px;" class="hud-tooltip" data-tooltip="Movement state: stationary (no), moving (yes), or route.">Move</span><span class="hud-tooltip" data-tooltip="Execution / trigger mode (parallel, route, or idle).">Run</span>
</div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;" class="slint-tone-good">Hero</span><span style="display: inline-block; width: 84px;">(8, 7)</span><span style="display: inline-block; width: 64px;">Up</span><span style="display: inline-block; width: 48px;">-</span><span style="display: inline-block; width: 48px;">no</span><span></span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">0</span><span style="display: inline-block; width: 84px;">(14, 5)</span><span style="display: inline-block; width: 64px;">Down</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span></span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 84px;">(8, 12)</span><span style="display: inline-block; width: 64px;">Left</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span></span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">2</span><span style="display: inline-block; width: 84px;">(19, 7)</span><span style="display: inline-block; width: 64px;">Right</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span></span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">3</span><span style="display: inline-block; width: 84px;">(3, 4)</span><span style="display: inline-block; width: 64px;">Down</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span></span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">4</span><span style="display: inline-block; width: 84px;">(11, 9)</span><span style="display: inline-block; width: 64px;">Down</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span></span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">38</span><span style="display: inline-block; width: 84px;">(0, 0)</span><span style="display: inline-block; width: 64px;">Down</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span class="slint-tone-good">parallel</span></div>
<div class="slint-row-view" style="color: #f1f5f9; white-space: pre; font-family: monospace;"><span style="display: inline-block; width: 48px;">47</span><span style="display: inline-block; width: 84px;">(0, 0)</span><span style="display: inline-block; width: 64px;">Down</span><span style="display: inline-block; width: 48px;">1</span><span style="display: inline-block; width: 48px;">no</span><span class="slint-tone-good">parallel</span></div>
</div>
</div>
</div>
<!-- Synchronized Companion Inspector Dock -->
<div class="slint-companion-dock">
<div class="companion-header">
<div class="companion-badge">
<span class="companion-badge-icon">📖</span>
<span data-role="companion-title">Tab 1 Reference: Engine Pacing &amp; Telemetry</span>
</div>
<span class="companion-sync-indicator">⚡ Synchronized to HUD Tab</span>
</div>
<div class="companion-panel active" data-companion-tab="slint-panel-engine">
<div class="companion-desc">Monitors host frame pacing, presentation swapchain latency, memory cache budgets, hero coordinate systems, and bytecode execution safety limits.</div>
<div class="companion-grid">
<div class="companion-item">
<div class="companion-item-title">⚡ Pacing &amp; Swapchain Telemetry</div>
<div class="companion-item-body"><b>Backend &amp; Presentation:</b> Active presentation engine: <code>wgpu</code> (hardware Vulkan/Metal/D3D12/GLES) or <code>softbuffer</code> (software CPU rasterizer).<br><b>FPS &amp; p95 Latency:</b> Hardware swapchain presentation rate. p95 tracks frame pacing jitter, with counters for <code>late &gt; 1ms</code>, <code>late &gt; 4ms</code>, and <code>double</code> tick catch-up bursts (<code>wolf_render::pacing</code>).<br><b>Ticks:</b> Cumulative 60 Hz simulation ticks executed since boot.</div>
</div>
<div class="companion-item">
<div class="companion-item-title">⏱️ Frame Budget Invariants</div>
<div class="companion-item-body"><b>Tick Duration:</b> Time spent in VM bytecode interpretation, physics collision, and tile updates. Nominal budget is &lt;2,000 µs (2.0 ms).<br><b>Draw Duration:</b> Time spent submitting scene-graph primitives and rasterizing tilemaps/sprites. Nominal budget is &lt;1,500 µs (1.5 ms).</div>
</div>
<div class="companion-item">
<div class="companion-item-title">💾 Memory &amp; Cache Budgets</div>
<div class="companion-item-body"><b>RSS / HWM:</b> Resident Set Size (real physical RAM mapped) vs High-Water Mark peak usage.<br><b>Texture Cache:</b> Decoded GPU texture memory vs 384 MB budget. Evictions only occur when budget is exceeded.<br><b>Glyph Cache:</b> Dynamic texture atlas entries for vector typography and bitmap fonts.</div>
</div>
<div class="companion-item">
<div class="companion-item-title">🗺️ Coordinate Spaces &amp; VM Limits</div>
<div class="companion-item-body"><b>Tri-Coordinates:</b> Hero is tracked across <code>Tile</code> (32px map grid), <code>Half-tile</code> (16px steps for 8-dir movement), and <code>Pixel</code> (smooth render interpolation).<br><b>Runaway Loop Safety:</b> VM limits execution to 5,000,000 bytecode commands per tick before forcing a yield to protect UI responsiveness.</div>
</div>
</div>
</div>
<div class="companion-panel" data-companion-tab="slint-panel-pictures">
<div class="companion-desc">Inspects active picture slots sorted in ascending back-to-front compositing depth (<code>PICTURE_COLUMNS</code>), anchor origins, and texture memory allocations.</div>
<div class="companion-grid">
<div class="companion-item">
<div class="companion-item-title">📐 Layering &amp; Depth Invariants</div>
<div class="companion-item-body"><b>ID:</b> Picture slot allocated (-9999 to 9999). Negative IDs indicate transient engine or UI pictures.<br><b>Z-Order:</b> Ascending compositing depth. Higher Z-values always rasterize on top of lower Z-values.<br><b>Type:</b> <code>File</code> (decoded bitmap/PNG), <code>Text</code> (rendered typography), or <code>Window</code> (9-slice dialogue skin).</div>
</div>
<div class="companion-item">
<div class="companion-item-title">🎯 Transform &amp; Anchor Semantics</div>
<div class="companion-item-body"><b>Position &amp; Size:</b> Screen coordinates (X, Y) relative to viewport. Size reflects decoded texture dimensions in pixels.<br><b>Anchor:</b> Origin reference for position and scaling (<code>Center</code>, <code>TopLeft</code>, <code>Bottom</code>, <code>TopRight</code>, <code>BottomRight</code>).<br><b>Scale &amp; Alpha:</b> Zoom multipliers WxH% (100% = 1:1) and opacity byte (0 = transparent, 255 = opaque).</div>
</div>
</div>
</div>
<div class="companion-panel" data-companion-tab="slint-panel-variables">
<div class="companion-desc">Live paginated inspection matrix across global integers (<code>V</code>), system registers (<code>Sys</code>), global strings (<code>S</code>), and common event self-variables (<code>C</code>).</div>
<div class="companion-grid">
<div class="companion-item">
<div class="companion-item-title">🔢 Integer Registers (V &amp; Sys)</div>
<div class="companion-item-body"><b>V[0..9999]:</b> General 32-bit signed integers divided into 500 pages (20 variables per page across 4 columns). Navigated using the <code>&lt;</code> and <code>&gt;</code> pager buttons.<br><b>Sys[0..99]:</b> Built-in runtime registers (e.g. <code>Sys[1]</code> = Play Time in seconds, <code>Sys[2]</code> = Gold, <code>Sys[5]</code> = Width, <code>Sys[6]</code> = Height).</div>
</div>
<div class="companion-item">
<div class="companion-item-title">🔤 String Registers &amp; Selves (S &amp; C)</div>
<div class="companion-item-body"><b>S[0..99]:</b> Dynamic string variables (inspected 6 per page).<br><b>C[0..9]:</b> Common Event Self Variables. 10 scratchpad registers scoped exclusively to the currently executing common event on the interpreter call stack.</div>
</div>
</div>
</div>
<div class="companion-panel" data-companion-tab="slint-panel-audio">
<div class="companion-desc">Monitors CPAL low-latency hardware output streams, background music channels, sound effect voice pool allocation, and the embedded General MIDI synthesizer.</div>
<div class="companion-grid">
<div class="companion-item">
<div class="companion-item-title">🔊 Audio Mixer &amp; Voices</div>
<div class="companion-item-body"><b>BGM / BGS:</b> Active stream asset path, loop start/end sample ranges, volume percentage, and playback pitch.<br><b>SE Voices:</b> Active voice allocations in the audio mixer pool.<br><b>Volume Multipliers:</b> Independent global percentage scalars for Master, BGM, and SE.</div>
</div>
<div class="companion-item">
<div class="companion-item-title">🎹 MIDI Synth &amp; Stream Latency</div>
<div class="companion-item-body"><b>MIDI Synthesizer:</b> Software synthesizer powered by <code>rustysynth</code>, rendering MIDI sequences using the embedded <code>microGM</code> SoundFont.<br><b>Low-Latency Stream:</b> Hardware stream buffer latency (nominal 4.0–13.6 ms), 48000 Hz, burst frames, and underrun counter (<code>xruns</code>).</div>
</div>
</div>
</div>
<div class="companion-panel" data-companion-tab="slint-panel-events">
<div class="companion-desc">Introspects map event actors, autonomous move routes, interpreter subroutine call stack frames, and parallel runner execution states.</div>
<div class="companion-grid">
<div class="companion-item">
<div class="companion-item-title">🎭 Event Actor Table (ACTOR_COLUMNS)</div>
<div class="companion-item-body"><b>ID:</b> Actor identifier. <code>Hero</code> indicates the player hero; integers indicate map events.<br><b>Tile &amp; Facing:</b> Current (X, Y) grid tile and direction facing (<code>Down</code>, <code>Left</code>, <code>Right</code>, <code>Up</code>).<br><b>Page &amp; Move:</b> Active event page resolved from conditions, and move state (stationary, moving, or route).<br><b>Run:</b> Trigger and execution mode (<code>parallel</code>, <code>route</code>, or idle).</div>
</div>
<div class="companion-item">
<div class="companion-item-title">🧵 Interpreter Call Stack &amp; Parallel Runners</div>
<div class="companion-item-body"><b>Call Stack:</b> Subroutine hierarchy: <code>#{depth} {frame} at command {pc}</code>.<br><b>Parallel Runners:</b> Active counts and ID lists for parallel common events (e.g. 38, 47) and parallel map events running alongside the main thread.</div>
</div>
</div>
</div>
</div>
</div>

---

## Tab 1: Engine Telemetry & Pacing

The **Engine** tab is the primary performance, pacing, and host health monitor. It aggregates real-time hardware telemetry and virtual machine boundaries:

### Performance & Pacing Invariants

| Telemetry Metric | In-Game Token | Nominal Range | Description & Host Invariants |
| :--- | :--- | :--- | :--- |
| **Presentation Rate** | `FPS: X` | `58.0 - 60.0 Hz` | Display surface refresh rate. Colored green (>= 58), amber (>= 30), red (< 30). |
| **VM Tick Duration** | `tick: Xus` (panel) / `tick: X.Xms` (pill) | `< 2,000 µs` (`< 2.0 ms`) | Rolling 500ms average time spent executing bytecode opcodes, physics collisions, and actor moves. |
| **Rasterize Duration** | `draw: Xus` (panel) / `draw: X.Xms` (pill) | `< 1,500 µs` (`< 1.5 ms`) | Rolling 500ms average time submitting scene-graph primitives and rasterizing tilemaps/sprites to framebuffer. |
| **Simulation Ticks** | `Ticks: X` | Monotonic counter | Cumulative 60 Hz simulation updates executed since engine boot. |
| **Frame Phases** | `Phases: VM / Prep / Render / UI` | Sum `< 16,600 µs` | The last frame split by phase, in microseconds: the ticks since the previous frame (VM), scene preparation (cameras, characters, scene assembly), world and picture rendering, and the windows plus the overlays the front end composes (UI). Shown where the engine has a clock (not in the browser). `just bench` prints their percentiles. |
| **Swapchain Jitter** | `present p95` | `< 16.7 ms` | 95th-percentile swapchain latency with counters for `late > 1ms`, `late > 4ms`, and `double` catch-ups. |
| **Process Memory** | `Mem: RSS / HWM` | Variable (MB) | Resident Set Size (real mapped RAM) vs High-Water Mark peak lifetime usage. |
| **GPU Texture Cache** | `Textures: M/Budget` | `≤ 384.0 MB` | Decoded RGBA texture atlas memory; evictions trigger when exceeding LRU budget. |
| **Glyph Atlas** | `Glyphs: X` | Dynamic | Total rasterized vector and bitmap font glyphs cached in texture memory. |
| **Audio Latency** | `Audio Latency` | `4.0 - 16.0 ms` | Hardware buffer latency, 48000 Hz stream health, buffer underruns (`xruns`), and reopens. |

### World Geometry, Hero Coordinates & VM Limits

| Category | Metric | In-Game Example | Invariant & Operational Range |
| :--- | :--- | :--- | :--- |
| **World Geometry** | Active Map ID & Grid | `Map: ID 4 Size: 20x15 TileSize: 32px` | Active map dimensions in tiles and native square tile pitch (16px or 32px). |
| **Hero Coordinates** | Tri-Coordinate System | `Tile (8,7) Half (16,14) Pixel (256,224)` | Grid tile `(X, Y)`, half-tile 8-dir step `(2X, 2Y)`, and smooth pixel lerp. |
| **Hero Traversal** | Movement & Flags | `Facing: Up Moving: no Speed: 8 No-Clip: OFF` | Facing direction, step movement pacing, and tile clipping override. |
| **Interpreter State** | Main Fiber | `Main: Idle` | Main thread interpreter execution state (`Idle`, `Running`, `Yielded`). |
| **Parallel Execution** | Common & Map Fibers | `Parallel Common: 2 active (38, 47)` | Active background fibers executing concurrently with main event thread. |
| **Runaway Safety** | Execution Guard | `limit 5000000 per tick` | Automatic loop safety limit preventing frozen frames on infinite while-loops. |
| **Runtime Diagnostics**| Fault Counter | `Faults: 0` | Hard engine faults (skipped commands, opcode decode errors, hangs). Non-fatal asset gaps (missing character sprites or tileset images) are counted apart as `Faults: 0  Warnings: 4`, with the count in yellow and the newest warnings listed beneath the header; the bug report gains a `## Warnings` section. |

---

## Tab 2: Pictures Inspector & Z-Order

The **Pictures** tab inspects all active picture display slots sorted in ascending back-to-front compositing depth (`PICTURE_COLUMNS`):

| Column | Type | Field Room | Invariant & Compositing Semantics |
| :--- | :--- | :--- | :--- |
| **ID** | `i32` | 4 chars | Allocated picture slot (-9999 to 9999). Negative IDs represent transient engine UI. |
| **Z** | `i32` | 6 chars | Layer compositing depth. Higher Z-values always rasterize on top of lower Z-values. |
| **Type** | `Enum` | 6 chars | Source representation: `File` (texture bitmap), `Text` (typography), or `Window` (9-slice). |
| **Position** | `(i32, i32)` | 12 chars | Framebuffer viewport coordinates `(X, Y)` relative to active screen buffer. |
| **Size** | `String` | 9 chars | Decoded texture dimensions `WxH` in pixels (e.g. `1815x1386`), or `-` if pending load. |
| **Scale** | `String` | 9 chars | Zoom multipliers `WxH%` (e.g. `75x75%`, where `100x100%` is native 1:1 scale). |
| **Alpha** | `u8` | 5 chars | Opacity byte from 0 (completely transparent) to 255 (completely opaque). |
| **Anchor** | `Enum` | 8 chars | Transform pivot origin: `Center`, `TopLeft`, `BotLeft`, `TopRight`, `BotRight`, `TopCtr`, `BotCtr`. |
| **Source/Text** | `String` | Dynamic | Asset file path, rendered text string snippet, or window skin reference. |

---

## Tab 3: Variables, Switches & Registers

The **Variables** tab provides a paginated, live inspection matrix for all global variables, system registers, dynamic strings, and common event scratchpads:

### Memory Bank Layout & Pagination

| Register Bank | Prefix | Capacity & Pagination | Data Type | Usage & Built-in System Allocations |
| :--- | :--- | :--- | :--- | :--- |
| **Global Integers** | `V[n]` | 10,000 registers (500 pages @ 20/page) | `i32` signed | General game logic, flags, quest states, counters, and math scratchpads. |
| **System Registers** | `Sys[n]` | 100 registers (5 pages @ 20/page) | `i32` signed | Engine telemetry: `Sys[1]` Play Time (sec), `Sys[2]` Gold, `Sys[5]` Width, `Sys[6]` Height. |
| **Global Strings** | `S[n]` | 100 registers (17 pages @ 6/page) | UTF-8 String | Player name, map display titles, save filenames, and story dialogue strings. |
| **Common Event Selves** | `C[n]` | 10 registers (`C[0..9]`) per common event | `i32` signed | Scratchpad registers scoped exclusively to the currently executing common event on call stack. |
| **Map Event Selves** | `Self[n]` | 5 registers (`Self[0..4]`) per actor | `i32` signed | Instance-scoped variables for individual map events (local state switches). |

---

## Tab 4: Audio Mixer & SoundFonts

The **Audio** tab monitors the host audio engine, polyphonic voice mixer, hardware stream latency, and General MIDI synthesizer:

### Audio Subsystem Specifications

| Subsystem | Metric / Field | Range / Format | Description & Host Behavior |
| :--- | :--- | :--- | :--- |
| **BGM Stream** | File, Volume, Pitch | `.ogg`, `.wav`, `.mid` (0–100%) | Primary background music with hardware looping points (`loop_start..loop_end`). |
| **BGS Stream** | Channel 0 Ambient | `.ogg`, `.wav` (0–100%) | Secondary ambient environmental background sound stream. |
| **SE Voice Pool** | `SE Voices: N` | Dynamic voice pool | Active polyphonic sound effects with automatic LRU voice stealing on mixer saturation. |
| **Volume Multipliers**| Master, BGM, SE | `0% - 100%` | Global logarithmic decibel volume attenuators. |
| **MIDI Synthesizer** | `SoundFont` | Embedded / `.sf2` | `rustysynth` software synthesizer powered by embedded `microGM` SoundFont. |
| **Audio Driver** | Format & Latency | `48000 Hz`, burst 96f, buf 192f | Low-latency CPAL output stream running in `LowLatency` performance mode. |
| **Stream Health** | `xruns` & `reopens` | Cumulative counters | Hardware buffer underruns (`xruns`) and audio stream device re-initializations. |

---

## Tab 5: Events & Interpreter Subroutines

The **Events** tab provides runtime introspection into map event actors, autonomous movement routes, and interpreter call stack frames:

### Event Actor & Call Stack Specifications

| Field / Column | In-Game Example | Type | Description & Execution Semantics |
| :--- | :--- | :--- | :--- |
| **Actor ID** | `Hero`, `0..23` | `Hero` / `u32` | `Hero` designates player actor; integers `0..N` designate map event actors. |
| **Tile Position** | `(8, 7)` | `(i32, i32)` | Current grid tile coordinates occupied on the active map grid. |
| **Facing Direction**| `Up`, `Down`, `Left` | `Direction` | Direction actor is currently facing (4-direction or 8-direction). |
| **Active Page** | `1`, `-` | `u32` / `-` | Active event page determined by condition switches and variables. |
| **Movement State** | `no`, `yes`, `Route` | Kinematic state | Stationary (`no`), actively moving (`yes`), or executing an autonomous move route. |
| **Execution Trigger**| `parallel`, `route` | Trigger mode | Parallel background fiber, player touch, action key trigger, or auto-run. |
| **Call Stack** | `#{depth} {frame} at {pc}` | Stack frame | Subroutine hierarchy tracking common event calls and return program counters. |
| **Parallel Runners**| `2 active (38, 47)` | Active fiber list | Concurrent background fibers running simultaneously alongside main event thread. |

---

## Diagnostic Architecture & Developer Tools

The EasyWolf diagnostics system consists of multiple decoupled layers:

The open panel's live figures are refreshed about 8 to 10 times a second, not on every frame, since each change redraws and uploads the whole window. What you do to the panel (a press, another tab or page, a scroll or pan, a quick tool, the speed stepper) and a change of window or interface size show on the next frame.

### 1. Corner Performance Badge (`wolf_render::overlay::HudMode`)
Configured in settings or launched via `--hud`, this lightweight corner badge displays:
- Modes: `Off`, `Minimal` (FPS only), `Standard` (FPS, frame time ms, tick/draw breakdown), `Detailed` (adds RSS memory and audio latency).
- Position: Configurable to any window corner (`TopLeft`, `TopRight`, `BottomLeft`, `BottomRight`).

### 2. Developer Map Overlays (`wolf_render::debug_overlay`)
- **Collision Bounds (`tint_tile`):** Tints blocked and impassable tiles directly on the game view.
- **Event ID Pills (`label`):** Overlays numeric event IDs and trigger badges above each event actor on the map.

### 3. Structured Telemetry Logging (`EASYWOLF_LOG`)
Engine logging directives configure fine-grained subsystem trace logs:
- `wolf_vm`: Logs each executed opcode and event ID (`op=121 evt=7`).
- `wolf_var`: Logs variable mutations (`V[3] += 5`).
- `wolf_xfer`: Logs map transfer requests.

### Bug report (`Report` chip) sections
Besides one section per tab, `## Warnings` and `## Faults`, the report carries:
- `## Compat & Call Stack`: `adjusted_version`, `game_exe_version`, `footer_byte`, screen size, `Sys[8]`, the full `CompatProfile`, every frame of the main interpreter (`#0 MapEv 4 ip=12`, `#1 CE 30 ip=3`) and the running parallel common / map events.
- `## Picture Details`: per shown picture its blend mode, scroll link, nearest scaling, angle, color, free-transform corners, frames left of a move, and the active command 290 effects.
- Variables: besides `V`, `Sys` and `S`, every non-zero map-event `Self[0..10]` and every set `C[0..100]` (numbers and strings) of each running common event.
- `## Recent Trace (n)`: while Developer Mode is on, the last 200 commands (`t=… cmd ev= p= ce= ip= op= args=`) and variable writes (`t=… var common[5] 0 -> 9`).

On desktop, with Developer Mode on, <kbd>F6</kbd> pauses the simulation (`[PAUSED]` in the title) and <kbd>.</kbd> steps exactly one tick per press while paused.

The panel's title row has three chips: `Copy` (the open tab), `Report` (the whole report) and `Bundle`. On desktop `Bundle` saves a bug bundle as <kbd>F10</kbd> does and shows `Saved` (or `Failed`); the browser saves no bundle, so there it copies the report.

### Savestates, the "time machine" and bug bundles (desktop)

While Developer Mode is on, the host records the input of the last 600 ticks (about 10 s) and, every 180 ticks, a savestate of the game before the tick runs, keeping the two newest. Both are dropped when Developer Mode is turned off, on a return to the title and when a savestate is restored. <kbd>Shift</kbd>+<kbd>F6</kbd> and <kbd>Shift</kbd>+<kbd>F7</kbd> save and load `quicksave.ewstate` (see [`.ewstate`](../formats.md#engine-savestate-format-ewstate)).

<kbd>F10</kbd> (or the `Bundle` chip) writes a `.ewbug.zip` into the same folder as `easywolf-hud-report.txt` and `easywolf.log` (the game's folder, else the executable's, the working directory or the temporary folder, the first that can be written):

| File | Contents |
| :--- | :--- |
| `manifest.json` | `schema_version` (1), `engine_version`, `timestamp_utc`, `game_title`, `adjusted_version`, `footer_byte`, `screen_size`, `tick`, `pre_state_tick`, `map_id`, `hero_tile`, `input_tick_base`, `input_complete`, `replay_ticks` and `host_switches` (pointer and tap settings, no-clip). |
| `state.ewstate` | The savestate of the frame the bundle was taken on. |
| `pre_state.ewstate` | The older rolling savestate (3 to 6 s earlier; the newer one when only one was taken). Absent without Developer Mode's recording. |
| `screenshot.png` | The game's logical frame, without the HUD or settings overlay. |
| `report.txt` | The `Report` chip's text. |
| `recent_input.jsonl` | Key changes from `input_tick_base` on, in `run_scenario`'s `input.jsonl` format; tick 0 is `input_tick_base` and its line presses every key held then. Keys are the logical buttons, `dik:0xNN` (a DirectInput key alone) and `pad:N` (gamepad button 1 to 16). |
| `recent_mouse.jsonl` | The pointer in `mouse.jsonl` format, ticks counted the same way, with explicit `dx` / `dy`. |

`input_tick_base` is `pre_state_tick` when there is a pre-state, so the pre-state plus the two scripts replay the last seconds before the bug tick for tick.

### Starting from a state: `--load-state` and `--paused`

`wolf-desktop --load-state PATH GAME` (`EASYWOLF_LOAD_STATE`) restores a `.ewstate` file, or a bundle's `state.ewstate`, as the game starts. `--paused` (`EASYWOLF_PAUSED=1`) starts in the developer pause on the first frame (or the loaded one). Either unlocks the developer keys for the session without Developer Mode.

### Headless reproducer: `replay_state`

```text
cargo run -p wolf-tools --bin replay_state -- <game_dir> <state.ewstate|bug.ewbug.zip> [OPTIONS]
```

| Option | Effect |
| :--- | :--- |
| `--pre` | With a bundle: restore `pre_state.ewstate` and replay `recent_input.jsonl` / `recent_mouse.jsonl` up to the bundle's tick, then print whether the tick, map and hero tile match the bundle's state. |
| `--ticks N` | Ticks to run after the restore (default 0, or `replay_ticks` with `--pre`). |
| `--input FILE` / `--mouse FILE` | `input.jsonl` / `mouse.jsonl` scripts for those ticks (tick 0 is the restored one); they replace the bundle's. |
| `--screenshot OUT.png` | The final logical frame. |
| `--report` | Prints the diagnostic report. |
| `--trace OUT.jsonl` | One JSON line per command run (`"kind": "cmd"`) and variable written (`"kind": "var"`), stamped with the tick. |
| `--unchecked` | Restores a state taken in another game. |

The host takes the bundle's `host_switches`; saves go to memory, and the play time does not advance (no clock), as in `run_scenario`.

### 4. Crash Context Telemetry
In the event of an unexpected error or panic, an atomic lock-free ring buffer (`crash_context::last_position`) records the final executed bytecode location (map ID, event ID, line, opcode, depth, total commands executed) and dumps a forensic report to `crash.log`.
