# wolf-host: Platform Abstraction Layer

Technical breakdown of the `wolf-host` crate: Virtual File System (VFS), audio pipeline, pure-Rust font discovery, overlay compositing, save/patch stores, and timing schedulers.

## Crate Responsibilities

`wolf-host` bridges the platform-agnostic simulation engine (`wolf-core`, `wolf-render`) with operating system capabilities:
- **Filesystem & Archive Abstraction:** Unified VFS across directories, ZIP archives, encrypted `.wolf` packages, and HTTP streaming.
- **Audio Decoding & Synthesis:** Symphonia decoders for Vorbis/MP3/WAV, sample-accurate loop tags, and `rustysynth` SoundFont MIDI.
- **Pure-Rust Picture Video (`video/`):** `#![forbid(unsafe_code)]` Ogg Theora (`3.2.x`) video decoder and 60 Hz frame player for `.ogv` pictures.
- **Font Discovery:** Pure-Rust system font discovery and fontconfig querying via `fontdb`.
- **Declarative In-Game UI:** Embedded Slint UI software rendering for launcher shelves, configuration tabs, and in-game overlays.
- **Game Management:** Save file validation with rollback protection (`SaveStore`) and layered mod patches (`PatchStore`).
- **Timing & Schedulers:** Deterministic 60 UPS simulation scheduling (`FixedTimestep`, `VsyncSteps`).

## Virtual Filesystem (VFS) & Archive Mounting

The VFS (`files.rs`, `containers.rs`, `archive_window.rs`) unifies disparate file storage backends into a single read interface:
- **Case-Insensitive Normalization:** Original WOLF RPG Editor titles author paths assuming Windows case-insensitivity (e.g. `Picture/hero.png` vs `picture/Hero.PNG`). The VFS maintains an internal lowercase lookup index, providing transparent case-insensitive resolution across Linux, macOS, Android, and Web without disk mutation.
- **Layered Virtual Filesystem (`LayeredFiles`):** Stacks isolated filesystem layers in order of precedence. When resolving a path, queries descend through active overlay mod layers (`PatchStore`), loose disk files (`DirFiles` / `Data/`), and finally mounted container packages (`Data.wolf`, `Graphic.wolf`). On disk, `DirFiles` offers `open_source` (`FileSource`), so `.wolf` containers stream requested entries on demand rather than loading whole into RAM. When playing directly from a `.zip` (`ZipFiles`), only the ZIP central directory stays resident for loose files, while any `.wolf` containers inside the `.zip` are read into RAM at launch (`layer_archives`); `.7z` and `.rar` solid archives decode into `MemoryFiles` in RAM at launch. The topmost matching file wins, ensuring modifications never overwrite base game archives.
- **Archive Key Configuration:** `ContainerRegistry` holds the `ArchiveKeyConfig` that `.wolf` archives are opened with: the compiled-in defaults (`default-framing` feature of `wolf-parsers`) plus anything the player added from an optional `keys.toml` (`merge_archive_keys`, `set_archive_keys`). The registry never removes a default, and the added bytes live in memory only.
- **Container Extension Points (`containers.rs`, `container_keys.rs`):** A front end or tool built on `wolf-host` adds container formats without changing the crate. `ContainerRegistry::with` asks a `ContainerProvider` after the built-in ones, and `ContainerRegistry::prepend` asks it before them, so it reads every container it claims. On disk the built-in `.wolf` reader is skipped for those containers, even when the provider uses the same id. `ContainerRegistry::with_key_resolver` adds a `ContainerKeyResolver`. A container refused for want of a key (`NeedsKey`, `WrongKey`, `Protected`) is shown to each resolver in order, together with its `ContainerContext`. That context holds the name it is mounted under, where it was found, its origin (`Folder`, `Files` or `Detached`), the game's `Game.exe` / `GamePro.exe`, opened only when asked for, and the files beside the container (`ContainerContext::read_sibling`: a plain file name in the container's own folder, matched ignoring case; none for a `Detached` container). The first resolver whose passphrase or `ArchiveKeyConfig` overlay mounts the container wins. Otherwise the first refusal stands. The checks that look at file names alone ask the registry which names are archives inside a game (`ArchiveNames::of(&registry)`; `ArchiveNames::BUILTIN` is `.wolf`): finding the `Data` folder (`find_data_root_reading`, `locate_game_dir_reading`, the desktop `is_data_dir`), the library scan (`scan_dirs_reading`), an import (`import_plan_reading`, `import_game_reading`, `Placement::registry`), a dropped ZIP or folder (`ingest_reading`, `load_archive_reading`), and the name-only refusal of a protection's renamed archives (`refusal_for_paths_reading`, `disk_refusal_reading`). A `Data.<ext>` or `BasicData.<ext>` archive a provider claims therefore names a game, and is not refused for its name; the content-based refusal still applies when the archive is read. A layer offers the executables through `GameFiles::open_executable`. A folder on disk looks beside its `Data` folder. A `.zip` keeps the executable's entry and reads it when asked. Files ingested in memory (`.7z`, `.rar`, a dropped folder) keep its bytes (`MemoryFiles::insert_executable`). A game imported into the library has no executable, because the import copies none. The registry is `Send + Sync`: its providers and resolvers are shared `Arc`s and its settings sit behind `RwLock`s. `ContainerRegistry::seed` therefore always hands a worker thread a `RegistrySeed` that keeps them, and the library's background start works with an extended registry too. The player front ends take their registry from the swap-point crate `wolf-plugin` (`container_registry()`, the built-in readers unless a local plugin is plugged: [Local Container Plugins](../guides/contrib_plugins.md)). The player registers no resolver, and the project does not accept providers or resolvers for protected data.
- **Refusals (`opt_out.rs`, `refusal.rs`):** A game is refused before it boots when it uses WOLF RPG Editor Pro protection (a protected header, or any `.wolfx` file other than a wrapped `.ttf.wolfx`, `.otf.wolfx` or `.ttc.wolfx` font) or when its developer asked not to be played. Keyless wrapped fonts (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) are decoded strictly in volatile RAM for typography rendering (never written to disk, and falling back cleanly when invalid or when `default-framing` is disabled). The opt-out list holds only SHA-256 hashes (`title_sha256` of the trimmed UTF-8 title in `Game.dat`, `game_dat_sha256` of the bytes of `Game.dat`), never a readable title.
- **Thread-Safe Layers (`Send + Sync`):** `GameFiles` and `ByteSource` are `Send + Sync` and shared as `Arc<dyn ...>`. A batch of textures (a map's tileset and character sheets, the pictures shown in one frame) is read, decrypted, unpacked and decoded on all cores at once through Rayon (in sequence on `wasm32`). `FileSource` reads archives on disk by position (`pread` on Unix and Android, `seek_read` on Windows) with no lock, so the parallel readers do not queue behind one file cursor. It deliberately does not memory-map them: creating a mapping is `unsafe`, and a file cut short under a mapping faults instead of failing a read. On Android, an archive stored uncompressed in the APK is read the same way, as a window of the APK file (`FileSource::from_range`); a compressed asset falls back to one locked reader.
- **Performance Hints (`perf_hint`):** A front end can tell the scheduler the target and the actual duration of every frame's work through the `PerformanceHint` trait (`NoHint` where the platform has no such service). The work of a frame is its engine phases and its present (`frame_work`). On Android 13 and later, `wolf-android` opens an `APerformanceHint` session (ADPF) for the game's thread, resolving the NDK functions at run time from `libandroid.so` since the app still runs from Android 8, and reports every game frame against the 60 Hz frame, so big.LITTLE devices keep the thread on a fast core ahead of a heavy frame.
- **Read-Ahead Cache (`WarmFiles`):** When a map is entered, the engine scans its event pages for the pictures (command 150) and sounds (command 140) they name in plain text, and worker threads read those files ahead into a bounded byte cache (`WARM_BYTES_MAX`, 32 MiB; files over `WARM_FILE_MAX`, 8 MiB, are skipped). The command that later shows or plays a file takes its bytes from the cache. Nothing in the game depends on this: a file that is not cached yet is read when it is asked for, with the same bytes. On `wasm32` nothing is read ahead.
- **Streaming Range VFS (`StreamingVfs`):** On Web/WASM, `streaming.rs` reads central directory records of remote ZIP archives and streams asset slices on demand via HTTP `Range` requests, avoiding multi-hundred megabyte initial game downloads.

<div id="vfs-resolver-widget" class="internals-widget-container">
  <div class="internals-widget-header">
    <div class="internals-widget-title">
      <span>Interactive Multi-Tier VFS Resolution Waterfall</span>
      <span class="widget-badge">LAYERED VFS</span>
    </div>
  </div>
  <div class="var-resolver-input-row">
    <input type="text" class="vfs-path-input" value="Picture/Face/Hero.png" placeholder="Enter relative asset path (e.g. Picture/Face/Hero.png)..." />
  </div>
  <div class="var-preset-pills">
    <span style="font-size: 11px; color: #94a3b8; margin-right: 6px; align-self: center;">Path Presets:</span>
    <button class="vfs-preset-btn" data-path="Picture/Face/Hero.png">Picture/Face/Hero.png</button>
    <button class="vfs-preset-btn" data-path="Data/BasicData/SysDatabase.project">Data/BasicData/SysDatabase.project</button>
    <button class="vfs-preset-btn" data-path="Data/MapData/Map001.mps">Data/MapData/Map001.mps</button>
    <button class="vfs-preset-btn" data-path="BGM/Battle01.mid">BGM/Battle01.mid</button>
    <button class="vfs-preset-btn" data-path="SE/Cursor.wav">SE/Cursor.wav</button>
    <button class="vfs-preset-btn" data-path="Patch/Graphics/Hero_Alt.png">Patch/Graphics/Hero_Alt.png</button>
  </div>
  <div class="vfs-step-waterfall">
    <div class="vfs-step-node" data-step="1">
      <span class="vfs-step-badge tier">Tier 1</span>
      <div style="flex: 1;">
        <strong style="font-size: 13px; color: var(--fg);">Memory Mod / Patch Overlay (PatchStore)</strong>
        <p style="margin: 2px 0 0 0; font-size: 11.5px; color: #94a3b8;">Checks for active hot-reload mod patches, language packs, or replacement textures in RAM.</p>
      </div>
      <span class="vfs-step-badge miss">PASSED</span>
    </div>
    <div class="vfs-step-node" data-step="2">
      <span class="vfs-step-badge tier">Tier 2</span>
      <div style="flex: 1;">
        <strong style="font-size: 13px; color: var(--fg);">Loose Directory Filesystem (Disk / Data/)</strong>
        <p style="margin: 2px 0 0 0; font-size: 11.5px; color: #94a3b8;">Scans game directory with case-insensitive normalization (<code style="font-size: 11px;">DirFiles</code> in <code style="font-size: 11px;">files.rs</code>; positional reads via <code style="font-size: 11px;">FileSource</code> in <code style="font-size: 11px;">file_source.rs</code>).</p>
      </div>
      <span class="vfs-step-badge miss">PASSED</span>
    </div>
    <div class="vfs-step-node matched" data-step="3">
      <span class="vfs-step-badge tier">Tier 3</span>
      <div style="flex: 1;">
        <strong style="font-size: 13px; color: var(--fg);">Mounted Container Archives (Data.wolf / Graphic.wolf)</strong>
        <p style="margin: 2px 0 0 0; font-size: 11.5px; color: #94a3b8;">Queries mounted DXArchive v3/v6/v8 containers via zero-copy byte slice or cached decoders.</p>
      </div>
      <span class="vfs-step-badge hit">MATCH / HIT</span>
    </div>
    <div class="vfs-step-node skipped" data-step="4">
      <span class="vfs-step-badge tier">Tier 4</span>
      <div style="flex: 1;">
        <strong style="font-size: 13px; color: var(--fg);">Remote HTTP Streaming Range VFS (StreamingVfs)</strong>
        <p style="margin: 2px 0 0 0; font-size: 11.5px; color: #94a3b8;">On Web/WASM: fetches exact file byte span via HTTP Range 206 without full download.</p>
      </div>
      <span class="vfs-step-badge miss">SKIPPED</span>
    </div>
  </div>
  <div class="archive-detail-card" style="margin-top: 14px;">
    <div class="archive-detail-grid">
      <div class="archive-detail-metric">
        <div class="metric-label">Target Asset Path</div>
        <div class="metric-val vfs-metric-result" style="color: #38bdf8;">Picture/Face/Hero.png</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Resolved Stream Type</div>
        <div class="metric-val vfs-metric-type">In-Memory Game Package Entry</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Memory &amp; Cache Tier</div>
        <div class="metric-val vfs-metric-cache" style="color: #34d399;">Container Slice (RAM only)</div>
      </div>
    </div>
  </div>
</div>

## Audio Synthesis and Sample Tag Looping

The host audio subsystem (`native_audio/`) prioritizes clickless, low-latency playback:
- **Pre-Decoded PCM & Byte Buffering:** Sound effects are pre-decoded into memory as raw PCM buffers (`Arc<[f32]>`). BGM tracks cache encoded file byte buffers (`Arc<[u8]>`) to minimize memory footprint, decoding on the fly or sample-accurately looping between `LOOPSTART` and `LOOPLENGTH` tags without gap clicks.
- **Capacity-Bounded Caches:** Music byte buffers are bounded by `BGM_CACHE_LIMIT = 4` active tracks, while decoded sound effects are bounded by `SOUND_CACHE_LIMIT = 64`. Reaching capacity flushes the table to guarantee bounded memory usage.
- **BlockRing MIDI Pipeline:** MIDI synthesis (`rustysynth`) runs on a dedicated worker thread, rendering 512-frame blocks into a bounded, recycling channel (`BlockRing`). The audio device callback drains buffers via non-blocking `try_recv()`, completely isolating real-time audio output from simulation load or synthesis spikes.
- **SoundFont Loader Abstraction:** `wolf-host` provides the `SoundFontLoader` trait to load General MIDI banks, while embedding of the default 128-instrument soundbank (`microGM.sf2`) is handled by the platform frontends (`wolf-desktop`, `wolf-web`).

## Pure-Rust Font Discovery and Typography (fontdb & skrifa)

EasyWolf enforces a strict zero-C-dependency architecture for text layout:
- **Zero C Dependencies (No FreeType / No HarfBuzz):** Font discovery relies on pure-Rust `fontdb`; faces are read in place by `skrifa` (the Fontations stack, `read-fonts` tables) and their outlines filled by `zeno` (`wolf_render::FontFace`), including the UI face of the launcher and overlays.
- **Windows GDI Parity:** `Game.dat` defines 4 font family slots (Primary + 3 sub-fonts). System Variable 125 (`lfWeight = Thick * 100`) sets the primary font weight (default `500` / Medium-Semibold). EasyWolf emulates GDI face matching: selecting Regular (400, lighter on a 500 tie) for Segoe UI and Regular for Meiryo, and parsing sub-font weights directly from family strings (`Black` → 900, `Bold` → 700, `Semibold` → 600).
- **VFS Font Scanning:** Automatically indexes `*.ttf`, `*.otf`, and `*.ttc` files across game root, `fonts/`, `Font/`, `System/`, `Data/Font/`, and `Data/fonts/` to depth 4, giving bundled or modded fonts top priority over OS fonts. Frontends with slow system font trees (such as Android) can pre-warm the process-wide system index via `wolf_host::warm_system_fonts()` on a background thread at launcher startup.
- **Multi-Platform Fallback Chains:**
  - Family-name lookup, as GDI. A font shipped with the game is also found by its full name, or by either name followed by `.ttf`, `.otf` or `.ttc`; a PostScript name finds nothing. A slot whose name finds no face takes `MS Gothic` (the face Windows' mapper picks) before the stand-in chain.
  - Japanese family alias normalization (`FAMILY_ALIASES`: `msゴシック` → `MS Gothic`, `メイリオ` → `Meiryo`, `游ゴシック` → `Yu Gothic`).
  - Metric-compatible Latin stand-ins (`SANS_ALIASES`: `Liberation Sans`, `Arial`, `Arimo`, `Noto Sans`, `Roboto`) for Windows sans-serifs (`Segoe UI`, `Arial`, `Tahoma`, `Verdana`, `Calibri`).
  - On Linux, macOS and the web, an absent `Segoe UI` is drawn with the bundled Selawik (`EasyWolf UI`), with the face chosen as above beneath it for each character Selawik lacks. Requests above weight 500 and italic names are left to that usual choice.
  - Secondary script fallbacks (`JAPANESE_FALLBACKS`, `ARABIC_FALLBACKS`, `SYMBOL_FALLBACKS`) and an embedded 8×8 bitmap font fail-safe to guarantee zero crashes on missing glyphs.

## Declarative UI (`wolf-host-ui` & `OverlayLayer`)

The declarative Slint bridges (`slint_launcher`, `slint_overlay`, `slint_hud`, `settings_overlay`, `settings_session`) live in `wolf-host-ui` (built on `wolf-host` and `wolf-ui`), so headless consumers (`wolf-host` tests and `wolf-tools`) do not compile `slint`:
- **Slint Software Renderer:** UI components defined in Slint (`crates/wolf-ui/ui/`) compile with `slint`'s `renderer-software` backend. Menus and launcher screens rasterize directly into pixel buffers.
- **OverlayLayer Compositing:** `wolf-host`'s `overlay_layer.rs` manages a 32-bit premultiplied alpha overlay surface with dirty-rectangle tracking (`LayerRect`). In-game configuration tabs, keybind remappers, and virtual touch pads blit onto the game viewport with minimal overhead.

## Game Library, Save Manager & Patch Store

High-level management of user data and title catalogs:
- **DiskLibrary (`library/`):** Scans game collections (title headers, icons, aspect ratios) for the visual launcher shelf, and provides `prepare_start` / `finish_start` (`StartJob`, `EnginePrep`) so archive mounting, `.dat` decoding, window skin / shadow textures, and font indexing run on a worker thread before assembling the `Session` on the event-loop thread.
- **SaveStore (`saves.rs`):** Manages `Save*.sav` files with atomic directory rollback backups (`backup_dir` with atomic `fs::rename`), ZIP export/import packaging, integrity marker verification (`easywolf-saves.txt`), and undo rollback.
- **PatchStore (`patches.rs`):** Reads `patches.txt` to apply layered directory and asset overlays (e.g., fan translations, high-res portraits, alternative music) without modifying original game files.

## Simulation Schedulers (`FixedTimestep`, `VsyncSteps` & Presentation Motion)

- **`FixedTimestep` & `TickSource::Auto`:** `wolf_host::timestep::FixedTimestep` provides monotonic wall-clock tick scheduling clamped to `MAX_CATCH_UP_TICKS = 5` (83.33 ms) plus `alpha(now)` sub-tick queries; `wolf_desktop::tick_source` adds `TickSource::Auto` and `VsyncWatchdog` to choose between VSync-locked stepping and precision timer waking (`TimerMode::Precise`).

- **`VsyncSteps`:** `wolf_host::vsync_steps::VsyncSteps` paces simulation ticks to integer display refresh multiples $k$ (120 Hz → $k=2$, 240 Hz → $k=4$), counting presentation frames rather than timers to eliminate phase drift and exposing per-vblank `alpha()`.

- **Presentation Snapshot & `SmoothCamera` (`engine/presentation.rs`):** Captures immutable tick-boundary `TickSnapshot` state (camera, hero/follower/event poses, panorama/fog offsets, and `PicturePose` transforms) so `EngineHost::render_frame_at(alpha: f32, render_dt: Duration, output_size: Option<(u32, u32)>)` interpolates visual motion (`frame_interpolation`, `subpixel_scrolling`) and optional closed-form damped camera tracking (`SmoothCamera`, `omega = 20.0` Subtle / `12.5` Smooth) above 60 Hz while `EngineHost::has_visual_motion()` lets frontends skip idle redraws.

## Surface Scaling and Aspect-Ratio Preservation

`scaler/mod.rs` computes viewport scaling geometry:
- **Aspect-Fit Calculations:** Preserves the native aspect ratio (4:3, 16:9, or custom) inside arbitrary window or display dimensions, calculating centering letterbox/pillarbox margins.
- **Pixel Formatting:** The host utility `to_surface_pixel` packs 32-bit `Color` values into `0x00RRGGBB` format, ready for direct blitting by presentation crates (`wolf-desktop`'s `softbuffer` or canvas frontends).

## Text Entry & CJK IME Inline Composition

Interactive string entry (Command 122 / keyboard entry) coordinates platform window events with in-game text rendering:
- **`TextEntry` State Machine:** The host manages cursor positioning, character entry limits, and committed text in `text_entry.rs`, communicating with the VM via `TextInputRequest` and `TextInputAnswer`.
- **IME Lifecycle (`Ime::Preedit`, `Ime::Commit`, `Ime::Disabled`):** During CJK composition (Japanese Kana/Kanji, Chinese Pinyin, Korean Hangul), preedit text is rendered directly inline at the cursor position.
- **Clause Underlining:** Active preedit composition displays a distinct underline, and the currently focused conversion clause receives a double-thickness underline. Upon `Ime::Commit`, text appends directly to the target system string without simulation latency, while cancelling drops uncommitted preedit text immediately.

## Ogg Theora Picture Video Playback

When a Show Picture command (`Command 150`) displays an `.ogv` file that exists in the VFS, `wolf-host` decodes it with the pure-Rust `#![forbid(unsafe_code)]` Theora I decoder in `video/` built on `ogg`:
- **Cross-Platform Safe Rust:** Header parsing, RLE bitstrings, macroblock modes, motion vectors, DC prediction, 2D iDCT, loop filtering, cropping, and BT.601 Y'CbCr-to-RGBA conversion run entirely in safe Rust across Desktop, Android, Web/WASM, and iOS.
- **60 Hz Pacing & Looping (`engine/videos.rs`, `engine/video_worker.rs`):** `EngineHost` supports synchronous deterministic decoding (`VideoDecodeMode::Sync`, used by `EngineHost::new`, headless tests, and `wasm32`) as well as non-blocking per-video background decode-ahead (`EngineHost::set_async_video(true)`, enabled automatically in live native desktop and Android sessions via `equip_host` and `desktop_host`). In async mode, a dedicated thread per playing `.ogv` opens the stream on a background thread and maintains up to `LOOKAHEAD_FRAMES = 4` decoded `Texture` frames ahead of the 60 Hz clock over an `Arc<(Mutex<RingState>, Condvar)>` ring with skip-RGBA catch-up and non-blocking cancellation on erase/drop. Both modes loop back to frame 0 when the filename contains `_loop.` or `_LOOP.`; non-looping videos hold their final frame.
- **Metrics & Fallbacks:** Picture Info (`Command 124`) reads the video pixel dimensions (fields `2`/`3`) as well as current playback position and total duration in milliseconds (fields `21`/`22`). Non-`.ogv` extensions and unreadable `.ogv` paths continue resolving to a silent `1x1` transparent stand-in without raising `MissingPicture` faults.

---

## Next Steps & Related Documentation

- **Web Runtime:** See how `wolf-host` abstractions adapt to the browser in [wolf-web Architecture](internals_web.md).
- **Core Engine:** Understand VM and event sequencing in [wolf-core Architecture](internals_core.md).
- **Audio & MIDI Semantics:** Learn more in [Audio Loop Tags & MIDI Synthesis](semantics_audio.md).
- **Overview:** Return to [Codebase Architecture & Internals](../codebase_internals.md).
