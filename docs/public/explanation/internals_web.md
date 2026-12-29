# wolf-web: Web Runtime & Clever Streaming Architecture

Architectural breakdown of the `wolf-web` crate: WebAssembly execution model, deterministic CPU rasterizer presentation via WebGL2/2D Canvas, Web Audio and SoundFont MIDI synthesis, and progressive asset delivery via **Clever Streaming**.

## Crate Responsibilities & Target Profile

`wolf-web` compiles the complete WOLF RPG Editor engine into WebAssembly targeting `wasm32-unknown-unknown`:
- **Zero OS Threading / Platform Dependencies:** Unlike `wolf-desktop` and `wolf-android`, which use `winit`, `rodio`, `cpal`, or `AAudio`, `wolf-web` links zero native desktop dependencies and relies entirely on standard Web APIs (`web-sys`, `js-sys`, `wasm-bindgen`).
- **Binary Footprint & SIMD Optimization:** The WebAssembly binary is post-processed via `wasm-bindgen` and optimized using `wasm-opt -O3` with bulk-memory, sign-extension, and non-trapping float-to-int operations enabled.
- **Frontend Independence:** Following EasyWolf's architectural boundaries, `wolf-web` holds zero Event VM or opcode simulation logic; it acts strictly as an I/O, presentation, and progressive delivery bridge.

## Presentation & Rendering Pipeline

Unlike web engines that compile custom GPU shaders in WebGL/WebGPU (which frequently cause shader compilation hiccups, WebGL context loss, and cross-browser driver bugs), EasyWolf uses a pure CPU software rasterizer:

```mermaid
flowchart LR
    VM["Event VM (wolf-core)"] --> Rasterizer["Software Rasterizer (wolf-render)"]
    Rasterizer --> FrameBuffer["Row-Major RGBA FrameBuffer"]
    FrameBuffer --> Presenter["Presenter Strategy (wolf-web)"]
    Presenter -->|Primary| WebGL2["WebGl2Presenter (GPU Textured Quad)"]
    Presenter -->|Fallback| Canvas2D["CanvasPresenter (2D Canvas putImageData)"]
    WebGL2 --> Screen["HTML5 Canvas (Integer Scaled & Letterboxed)"]
    Canvas2D --> Screen
```

### Presenter Strategy (`WebGl2Presenter` & `CanvasPresenter`)
Paths in `crates/wolf-web/src/presenter.rs` and `crates/wolf-web/src/canvas.rs`:
- **`WebGl2Presenter` (Primary):**
  - Blits the rendered CPU frame buffer as an uncompressed 2D texture over a screen-aligned quad in device pixels.
  - Enforces exact integer scaling multiples (1x, 2x, 3x) and sharp nearest-neighbor texture sampling (`GL_NEAREST`).
  - Centers the frame within the browser window with authentic letterbox margins.
- **`CanvasPresenter` (Fallback):**
  - If WebGL2 is disabled or unavailable in the client environment, the engine gracefully falls back to copying the frame directly to an HTML5 2D canvas via `putImageData` at native game resolution, letting CSS handle scaling.
- **Benefits:** Instant startup with zero shader warmup stalls, zero GPU pipeline driver crashes, and byte-for-byte pixel parity across all browsers and operating systems.
The settings and diagnostics layer has a canvas of its own, which is written only when the layer's
revision changes, as on the desktop and Android; after a hidden tab or a restored graphics context
it is written whole.
A frame identical to the one on screen is not uploaded again (`?present_all=1` uploads every one).

## Audio Subsystem & SoundFont Synthesis

Browser audio is orchestrated through the Web Audio API (`crates/wolf-web/src/audio.rs`):

- **Synchronous Waveform Decoding (Symphonia):** Ogg Vorbis, MP3, and WAV audio streams are decoded in pure Rust using `symphonia` into cached `AudioBuffer` nodes upon first read.
- **Software MIDI Synthesis (`rustysynth`):** MIDI BGM tracks are synthesized in software using a General MIDI SoundFont (`soundfont.sf2`). The SoundFont is fetched dynamically by the hosting page and injected via `WebRunner::set_soundfont`. Rather than invoking unstable Web MIDI APIs, `WebAudio::pump` renders audio samples ahead of the audio context clock each frame (`MIDI_LOOKAHEAD = 0.3s`, `MIDI_BLOCK_FRAMES = 2048`) and schedules blocks seamlessly back-to-back.
- **Text-to-Speech Integration:** Japanese and English speech commands route directly to the browser's native Web Speech API (`crates/wolf-web/src/speech.rs`, `SpeechSynthesisUtterance`). The volume, rate and voice-name mappings are shared with the other platforms ([Synthetic Voice](semantics_audio.md#synthetic-voice)).
- **Autoplay Handling:** Browsers start the `AudioContext` suspended until the player clicks or taps the canvas (`WebAudio::resume`). Sound effects triggered while suspended are safely discarded to prevent ear-splitting audio bursts upon initial resume.

## Simulation Pacing & Game Loop

- **`requestAnimationFrame` Scheduling:** Frame dispatch is synchronized to the browser's display refresh rate (`crates/wolf-web/src/clock.rs`).
- **Tick Accumulator & Catch-Up Logic:** The Event VM runs at a fixed 60 Hz cadence. Real elapsed delta time feeds a tick accumulator.
- **Spiral-of-Death Protection (`MAX_CATCH_UP_TICKS = 5`):** When browser tabs are backgrounded or throttled, delta time accumulates. To prevent physics drift or infinite catch-up loops upon tab refocus, the engine clamps catch-up execution to at most **5 ticks** (83.33 ms) per wake-up, discarding any excess backlog.

## Clever Streaming: Progressive Range Delivery

### Architectural Motivation
WOLF RPG Editor titles typically range from 50 MB to over 1.5 GB in size due to uncompressed WAV audio, high-resolution cutscene illustrations, and extensive soundtrack libraries. Traditional web ports require downloading the entire archive upfront before playing, introducing multi-minute loading screens.

### Five-Phase Streaming Lifecycle
EasyWolf implements **Clever Streaming** (`crates/wolf-web/src/streaming.rs` and `crates/wolf-host/src/streaming.rs`), allowing games to boot to the title screen and opening map in **2 to 5 seconds** while downloading only **2% to 5%** of the archive:

```mermaid
flowchart TD
    Zip["Remote game.zip (e.g. 500 MB)"]

    subgraph Phase1["Phase 1: Tail Discovery (64 KB)"]
        TailReq["Range: bytes=(total-65536)-(total-1)"]
        Index["Parse EOCD & Central Directory → StreamingIndex"]
    end

    subgraph Phase2["Phase 2: Tier 1 Bootstrapping (~5-15 MB)"]
        Core["Fetch Core Data: Game.dat, SysDataBase, CommonEvent"]
        StartMap["Extract Starting Map from SysDataBase"]
        Visuals["Fetch Boot Visuals: Hero, Tileset, Fonts, Window Skins, UI SE"]
        TitlePlayable["Game Boots to Title Screen & Map 1"]
    end

    subgraph Phase3["Phase 3: Predictive Scene Prefetching"]
        Xfer["Map Transfer Triggered"]
        SceneDeps["Inspect Destination .mps: Tilesets, Sprites, Pictures"]
        Preload["Fetch Scene Dependencies Before Transition Ends"]
    end

    subgraph Phase4["Phase 4: Non-Blocking Idle Hydration"]
        Idle["requestIdleCallback (Link-Aware ByteBudget)"]
        LowPri["Fetch Remaining Assets (FetchPriority::Low)"]
    end

    subgraph Phase5["Phase 5: Persistent CacheStorage"]
        CacheStore["Store Entries in CacheStorage (easywolf:slug.size:v1)"]
        FullCached["100% Cached Locally &rarr; Fully Offline Ready"]
    end

    Zip --> TailReq --> Index --> Core --> StartMap --> Visuals --> TitlePlayable
    TitlePlayable --> Xfer --> SceneDeps --> Preload
    TitlePlayable --> Idle --> LowPri --> CacheStore --> FullCached
```

<div id="clever-streaming-calc-widget" class="internals-widget-container">
  <div class="internals-widget-header">
    <div class="internals-widget-title">
      <span>Interactive Clever Streaming &amp; TTI Simulator</span>
      <span class="widget-badge">PROGRESSIVE RANGE I/O</span>
    </div>
  </div>
  <div class="calc-controls-grid">
    <div class="calc-field">
      <label>Game Archive Size: <strong class="calc-size-val" style="color:#ff7043;">350 MB</strong></label>
      <input type="range" class="calc-size-slider" min="50" max="1500" step="25" value="350" />
    </div>
    <div class="calc-field">
      <label>Player Network Connection:</label>
      <select class="calc-speed-select">
        <option value="1.5">3G Mobile (1.5 Mbps)</option>
        <option value="25" selected>4G LTE / Fast Mobile (25 Mbps)</option>
        <option value="100">5G / Home Broadband (100 Mbps)</option>
        <option value="1000">Gigabit Fiber (1,000 Mbps)</option>
      </select>
    </div>
  </div>
  <div class="calc-metrics-row">
    <div class="calc-metric-card">
      <div class="calc-metric-num calc-metric-tti" style="color: #34d399;">2.4 s</div>
      <div class="calc-metric-label">Time to Title Screen (TTI)</div>
    </div>
    <div class="calc-metric-card">
      <div class="calc-metric-num calc-metric-bytes" style="color: #38bdf8;">12.3 MB (3.5%)</div>
      <div class="calc-metric-label">Boot Payload Downloaded</div>
    </div>
    <div class="calc-metric-card">
      <div class="calc-metric-num calc-metric-saved" style="color: #ff7043;">97.8% Faster</div>
      <div class="calc-metric-label">Time Saved vs Full Download</div>
    </div>
    <div class="calc-metric-card">
      <div class="calc-metric-num calc-metric-fulltime" style="color: #94a3b8;">112 s</div>
      <div class="calc-metric-label">Traditional Full Download</div>
    </div>
  </div>
  <div style="font-size: 11px; text-transform: uppercase; color: #94a3b8; font-weight: 700; margin-top: 10px;">
    Initial Boot Payload vs Deferred Background Streaming
  </div>
  <div class="calc-bar-track">
    <div class="calc-bar-boot" style="width: 3.5%;" title="Boot Payload (3.5%)"></div>
    <div class="calc-bar-saved" style="width: 96.5%;" title="Deferred Background Streaming (96.5%)"></div>
  </div>
</div>

#### Phase 1: Central Directory Tail-Fetch (`TAIL_LEN = 65,536`)
Standard ZIP archives store their central directory at the very end of the archive:
1. When navigating to `index.html?stream=game.zip`, the player issues a single HTTP Range request for the archive's last 65,536 bytes (`Range: bytes=(total - 65536)-(total - 1)`).
2. The engine parses the **End of Central Directory (EOCD)** record (`locate_zip_directory`).
3. If the central directory spans further back than 64 KB, a targeted second range request retrieves the exact directory bytes (`DirectoryPlan::Fetch`).
4. An in-memory `StreamingIndex` is constructed. Within milliseconds, the engine knows the exact byte offset, compressed length, uncompressed size, and CRC32 of every asset in the game, **without downloading any file content**.

#### Phase 2: Tier 1 Bootstrapping (`hydrate_tier1_boot`)
Before rendering the title screen, the player fetches only the indispensable foundation files:
- **Core System Files (`tier1_core_paths`):** `BasicData/Game.dat`, `BasicData/System.dat`, database files (`SysDataBase.dat`, `DataBase.dat`, `CDataBase.dat`), `TileSetData.dat`, and `CommonEvent.dat` (or container `.wolf` packages).
- **Starting Map Detection:** The engine parses `SysDataBase.dat` in memory to extract the player's initial map ID and starting coordinates (`load_start_position`). It then immediately fetches that specific `.mps` map file (`start_map_path`).
- **Boot Visuals & Audio (`boot_visual_paths`):**
  - Map tileset graphic, autotiles, and panorama image.
  - Hero character sprite sheet.
  - Initial map event character sheets and visible picture graphics.
  - UI window graphics and cursors (`SystemFile/`, `SystemGraphic/`).
  - TrueType/OpenType font files (`Font/`, `.ttf`, `.otf`, `.woff2`).
  - Core system sound effects (cursor, confirm, cancel, buzzer) from the system database, capped under an initial bandwidth budget of **2 MB** (`BOOT_SE_BUDGET`).

#### Phase 3: Predictive Scene & Map-Transfer Prefetching
When the player triggers a map transfer, the engine does not wait for a missing asset error:
1. The Event VM identifies the destination map ID (`target_map_path`).
2. `wolf-core::extract_scene_dependencies` inspects the target map's event commands, extracting character sheets, pictures, and background graphics (`map_visual_paths`).
3. The engine dispatches high-priority HTTP range requests to download these assets *during the screen fade-out transition*. By the time the screen fades in, all visual assets are present in memory.
4. Any unexpected asset requested mid-game is fetched on-demand at standard priority (`FetchPriority::Auto`).

#### Phase 4: Non-Blocking Background Idle Hydration
While the player is reading dialogue or navigating menus:
- A background hydrator runs during browser idle callbacks (`requestIdleCallback` / microtask timers).
- Unfetched assets (unvisited maps, late-game BGM, extra cutscenes) are fetched progressively in batches.
- Requests use the browser's Fetch Priority API with `priority: "low"` (`FetchPriority::Low`), ensuring they never compete with active audio or immediate scene rendering.
- Batch sizes are governed by an adaptive `ByteBudget` matched to connection throughput.
- Once 100% of the archive has been fetched, the game is completely self-contained and will never issue another network request.

#### Phase 5: Persistent CacheStorage Integration
Fetched entries from the remote `.zip` bundle (never decoded `.wolf` package contents) are stored in the browser's persistent `CacheStorage` API under a versioned cache namespace (`easywolf:<slug>.<size>:v1`):
- **Zero-Network Subsequent Boots:** Returning players load the entire game directly from disk cache, starting instantly even when offline.
- **Automatic Invalidation:** The cache key embeds the archive's exact byte size. If a game developer uploads an updated `game.zip`, the size changes, causing the engine to cleanly detect and replace the stale cache (`is_stale_cache`).

#### Real-Time Streaming Telemetry (<kbd>F1</kbd>)
Pressing <kbd>F1</kbd> opens the diagnostics HUD on the **Engine** tab, which displays live streaming metrics:
- Formatted as `Stream: <cached_mb>/<total_mb> MB (<percent>%) [<state_label>]`.
- Real-time progress updates across `Downloading`, `Paused`, `Stalled`, and `Complete` states.

## Virtual Filesystem (VFS) & Sideloading

In addition to remote streaming, EasyWolf supports instant local sideloading:

1. **Multi-Format Archive Demuxing & JS-Heap Backing:** Drag-and-drop `.zip`, `.7z`, or `.rar` archives directly onto the canvas (`crates/wolf-web/src/sideload.rs`, `crates/wolf-web/src/js_bytes.rs`). For `.zip` drops, the page reads only the central directory and needed entries via `Blob.slice()` and `DecompressionStream("deflate-raw")`; across `.zip`, `.7z`, `.rar`, and dropped folders, file payloads remain in `Uint8Array` buffers on the JavaScript heap (`JsBytesSource` implementing `ByteSource`) rather than filling WASM32 linear memory.
2. **Directory Dropping:** Dropping an uncompressed game folder reads only the files the game needs and keeps them on the JavaScript heap (`JsBytesSource`), mounting `.wolf` containers lazily via `open_source`.
3. **Encoding Normalization:** WOLF RPG Editor titles commonly contain Japanese Shift-JIS (`CP932`) path encodings. EasyWolf automatically normalizes filenames to UTF-8 and handles case-insensitive path lookups seamlessly.
4. **Optional `keys.toml`:** Dropping a `keys.toml` on the drop zone, or pasting it into the "Archive keys (optional)" panel and importing it, passes it to the handle's `set_archive_keys` method. The file is additive to the built-in defaults, is kept in browser `localStorage` only, and is never uploaded.
5. **100% Client-Side Privacy:** Dropped game files are read entirely within the browser's local memory sandbox; zero game data or save files are ever transmitted to a remote server.

## Save Persistence & Offline PWA Storage

The Web Player is configured as a standalone Progressive Web App (PWA):

- **Atomic Web Storage Save Persistence:** In-game saves (`Save*.sav`) are persisted atomically to browser `localStorage` (`crates/wolf-web/src/folder.rs`, `LocalStorage` implementing `SaveStore`). Keys are isolated per game slug under `easywolf:<slug>:save:` namespaces, persisting across browser restarts and offline play.
- **ServiceWorker Caching (`sw.js`) & Build Versioning:** The service worker uses a network-first, revalidated strategy for core application shell assets (`wolf_web.js`, `wolf_web_bg.wasm`, `index.html`, `manifest.webmanifest`, icons), falling back to the `easywolf-shell:v2` cache when offline. Builds emit `pkg/version.json` with a content digest so the page cache-busts module imports and detects newer deployments automatically. Asset downloads and SoundFont requests pass through untouched.
- **Byte ranges:** The requests for parts of a streamed archive skip the browser's HTTP cache
  (`cache: "no-store"`), which keeps one entry per file and can give up a range of a large one. What
  is fetched is kept in CacheStorage (Phase 5).
- **Folder builds:** `build.sh` writes `game/versions.json`, a hash per file. The page puts it in
  the file's address (`?v=`) and asks the server whether its copy is current, so an updated game
  never mixes old and new files. A deployment without it downloads every file on each visit, and so does a file too large for the
  browser's cache.
- **Installable Desktop/Mobile App:** Players can install the Web Player from their browser's address bar to run it in a dedicated window without browser chrome.

---

## Next Steps & Related Documentation

- **Live Web Player:** Try the game in your browser at the [Live Web Player](../play/index.html).
- **Web Quickstart Tutorial:** Read the [Browser & Web Player Quickstart](../tutorials/quickstart_browser.md).
- **Host Abstraction:** Inspect the VFS and streaming backends in [wolf-host Abstraction](internals_host.md).
- **Overview:** Return to [Codebase Architecture & Internals](../codebase_internals.md).
