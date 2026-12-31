# wolf-host

[![Docs](https://img.shields.io/badge/docs-internals--host-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_host.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_host/)
[![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fmysterken.github.io%2FEasyWolf%2Fcoverage%2Fbadge-wolf-host.json)](https://mysterken.github.io/EasyWolf/coverage/)

> **Platform abstraction layer, virtual file system, audio synthesis, and game runner.**

`wolf-host` is the central coordinator of EasyWolf. It unites `wolf-parsers`, `wolf-core`, and `wolf-render` into a unified running game instance ([`EngineHost`](src/engine/mod.rs)). It exposes clean platform abstractions for file loading, archive streaming, audio playback, display scaling, settings and library state, and input dispatch across Desktop, Android, and Web frontends.

`wolf-host` depends on no UI toolkit: the Slint settings modal, developer HUD and launcher live in [`wolf-host-ui`](../wolf-host-ui/), which draws them into this crate's overlay layer. Headless tools (`wolf-tools`) therefore build without Slint.

---

## Architecture & Subsystems

| Module | Responsibility | Key Structs & Traits |
| :--- | :--- | :--- |
| [`engine`](src/engine/) | Engine game loop, tick pacing, and frame rendering | `EngineHost`, `EnginePrep`, `MemoryPressureLevel`, `PendingTransfer` |
| [`engine::bug_bundle`](src/engine/bug_bundle.rs) | Developer Mode's recording and the `.ewbug.zip` bundle: a few seconds before the bug, and the save the game was loaded from with every input since | `BundleExtract`, `BundleStart`, `StartAction` |
| [`moments`](src/moments.rs), [`engine::moments`](src/engine/moments.rs) | "Save anywhere": moment files, their folder, taking a moment and going back to one | `MomentFiles`, `MomentFolder`, `MomentKind`, `CapturedMoment` |
| [`history`](src/history.rs) | The messages and choices of the session, held in memory | `MessageHistory`, `HistoryEntry` |
| [`library`](src/library/), [`own_saves`](src/own_saves.rs) | Game shelf discovery, the remembered name each game's files are kept under, the saves a game came with, background start preparation, and sessions | `GameLibrary`, `DiskLibrary`, `StartJob`, `PreparedStart`, `Session` |
| [`files`](src/files.rs) | Unified Virtual File System (VFS) abstraction | `GameFiles`, `MemoryFiles`, `LayeredFiles`, `DirFiles` |
| [`file_source`](src/file_source.rs) | Lock-free positional reads of an archive on disk (or a window of a package file) | `FileSource` |
| [`warm_files`](src/warm_files.rs) | Read-ahead cache filled on worker threads when a map is entered | `WarmFiles`, `WARM_BYTES_MAX` |
| [`gamepad`](src/gamepad.rs) | Physical gamepads in the W3C standard layout to game keys, shared by desktop and web | `standard_snapshot`, `either`, `settings_nav` |
| [`custom_controls`](src/custom_controls/), [`game_controls`](src/game_controls.rs) | Per-game keyboard/gamepad remapping, Hold/Toggle latching, touch layout editor state, and `controls.toml` persistence | `CustomControlsProfile`, `ControlTarget`, `TouchControlSpec`, `GamepadBinding`, `ButtonLatch` |
| [`pack_config`](src/pack_config.rs) | Commercial distribution manifest (`easywolf.toml`), presets, locked settings, Quick Actions, and embedded trailer parsing | `PackConfig`, `PackPreset`, `UiOverrides`, `DesktopWindowConfig` |
| [`perf_hint`](src/perf_hint.rs) | Frame work reports to the OS scheduler (Android ADPF) | `PerformanceHint`, `NoHint`, `frame_work` |
| [`phase_lock`](src/phase_lock.rs) | Moves each tick's wake-up so its picture is queued clear of a screen deadline, and lets go while the graphics chip is behind | `PhaseLock` |
| [`pipeline_cache`](src/pipeline_cache.rs) | The GPU driver's compiled pipelines, kept between runs (feature `gpu`) | `PipelineCacheFile` |
| [`containers`](src/containers.rs) | Archive registry (`.zip`, `.7z`, `.rar`, `.wolf`) & key config | `ContainerRegistry`, `ContainerProvider`, `ArchiveKeyConfig`, `ArchiveNames` (the archive names name-only checks ask about) |
| [`container_keys`](src/container_keys.rs) | Where a container was found: its game's executables and the files beside it | `ContainerContext`, `ContainerSiblings`, `GameExecutables` |
| [`saves`](src/saves.rs), [`save_history`](src/save_history.rs) | Save export, import and undo; earlier copies of the save files a game writes over, kept beside its `Save` folder and restored from the Saves Manager (native only) | `SaveStore`, `SaveHistory`, `KeptSave` |
| [`patches`](src/patches.rs) | Non-destructive overlay mods & translation layers | `PatchStore`, `PatchPlan`, `PatchEntry`, `patch_plan` |
| [`native_audio`](src/native_audio/) | Lock-free MIDI synthesis & SoundFont sound bank | `native_audio` (`rodio` + `rustysynth` when enabled) |
| [`speech`](src/speech.rs) | Synthetic voice for command 122's `<<MS_VOICE_PLAY`: installed by each frontend (`NullSpeech` by default) | `SpeechEngine`, `NullSpeech` |
| [`block_ring`](src/block_ring.rs) | Lock-free audio ring buffer for dedicated threads | `BlockRing` |
| [`scaler`](src/scaler/) | Aspect ratio preservation, integer & fractional scaling | `scaler` viewport layout helpers |
| [`preferences`](src/preferences.rs), [`settings`](src/settings.rs) | Persistent settings management (`settings.ini`) and settings modal menu navigation | `SettingsStore`, `PlayerSettings`, `SettingsNav`, `default_settings_path` |
| [`overlay_layer`](src/overlay_layer.rs) | Premultiplied pixel layer the [`wolf-host-ui`](../wolf-host-ui/) screens draw into, composited over the frame | `OverlayLayer`, `LayerRect`, `composite_onto` |
| [`crash_report`](src/crash_report.rs), [`refusal`](src/refusal.rs), [`opt_out`](src/opt_out.rs) | Automated diagnostics & launch policy guards | `Refusal`, `refusal_of_with`, crash context capture |

## Feature Flags

| Feature | Default | Description |
| :--- | :--- | :--- |
| `archive-zip` | **Yes** | Built-in ZIP game archive reader. |
| `archive-7z` | **Yes** | 7-Zip (`.7z`) archive reader (via `sevenz-rust2`). |
| `archive-rar` | **Yes** | RAR (`.rar`) archive reader (via `rars`). |
| `bundled-sample` | No | Bundles sample assets for standalone sample builds. |
| `native-audio` | No | Native audio backend powered by `rodio` and `rustysynth`. |
| `winit-keys` | No | Keyboard scancode mapping for `winit` desktop windowing. |
| `mem-stats` | No | Detailed memory accounting and cache footprint telemetry. |
| `gpu` | No | Draws frames with the hardware scene rasterizer (`EngineHost::attach_gpu_renderer`, `wolf_render::gpu::GpuRenderer`); native frontends enable it. Without a renderer, or for a frame it cannot draw identically, the CPU rasterizer draws. |
| `test-support` | No | In-memory ZIP, 7z, and RAR builders used by frontend test suites. |

> **Web builds (`wasm32`):** Compile with `--no-default-features --features archive-zip` to produce lean WASM binaries without native I/O or multi-threading crates.

## Usage Example

```rust
use wolf_host::preferences::{SettingsStore, default_settings_path};

// Load persistent settings (missing or malformed files fall back cleanly to defaults)
let store = SettingsStore::new(default_settings_path());
let settings = store.load();
println!("Master Volume: {}%", settings.master_volume);
```

---

## In-Depth Documentation

* [**Host Architecture, VFS & Audio Synthesis**](https://mysterken.github.io/EasyWolf/explanation/internals_host.html): Architecture of the lock-free audio synthesis ring, archive mounting, and translation patch layering.
* [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_host/): Full public API reference.

## Testing & Quality Assurance

```bash
# Run host unit tests
cargo test -p wolf-host

# Run host unit tests with native audio features enabled
cargo test -p wolf-host --features native-audio
```
