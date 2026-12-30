# wolf-desktop

[![Docs](https://img.shields.io/badge/docs-quickstart--desktop-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_desktop/)

> **Standalone desktop player with hardware-accelerated WGPU presentation and console game shelf.**

`wolf-desktop` is the native desktop runner for EasyWolf, supporting **Windows (x64, x86, ARM64), Linux (Desktop & Steam Deck), and macOS (Apple Silicon & Intel)**. It wraps [`wolf_host::EngineHost`](../wolf-host/) in a responsive `winit` window with dual presentation backends: hardware compositing via `wgpu`, and a CPU software fallback via `softbuffer`.

> **Note on Rustdoc Surface:** As a desktop application crate ([`main.rs`](src/main.rs)), `wolf-desktop` keeps internal windowing, CLI parsing, and presenter modules private so downstream host wrappers interact only with [`run`](src/lib.rs) and [`default_window_scale`](src/lib.rs).

## Key Features

* **Direct Game & Archive Execution:** Launch directly from an uncompressed game directory or a `.zip`, `.7z`, or `.rar` archive without copying files out first.

* **Dual Presentation Backends:** `--renderer auto` selects hardware `wgpu` (DirectX 12 first on Windows, Vulkan/Metal elsewhere, OpenGL fallback) and falls back to CPU `softbuffer` when needed, including when the only adapter is a software adapter (`llvmpipe`, `lavapipe`); `--renderer wgpu` still accepts it. On hybrid-GPU machines, `--gpu-power low` (default, `EASYWOLF_GPU_POWER`) requests the integrated GPU with `MemoryHints::MemoryUsage`; pass `--gpu-power high` to select the discrete GPU. On `wgpu`, frames are drawn by the hardware scene rasterizer (`wolf_render::gpu::GpuRenderer`) and the display pass samples them in place in VRAM (backends that cannot view the frame as sRGB, such as OpenGL ES, copy it into the display texture first); the CPU rasterizer draws frames it cannot draw identically.

* **Console Game Shelf:** Launch `wolf-desktop` with no arguments to open the interactive game library browser with box art cards and settings.

* **In-Game Diagnostics & Settings:**
  * **F1 / F3 / F7 / F8 / F9:** Performance and telemetry HUD overlay tabs (frame time, UPS, active events, variables, memory stats).
  * **F2:** In-game settings modal (display, audio, controls, system).
  * **Page Down / Page Up:** Save anywhere / message history (also a controller's right stick press / `Select` and the mouse's side buttons). Moments are kept beside the game's `Save` folder.
  * **F12:** Soft reset back to the game title screen.

* **Plug-and-Play Packager (`--pack`):** Turn a game folder into standalone Windows, Linux, macOS, Android (signed APK), and Web (PWA) builds with no compiler or SDK. Released EasyWolf runtimes are downloaded once (verified against `SHA256SUMS.txt`), cached, and repacked in pure Rust through [`wolf-packer`](../wolf-packer).

* **Custom Key Configs (`keys.toml`):** Supports `--keys-file <PATH>` / `EASYWOLF_KEYS_FILE` plus `--game-passphrase <HEX>`.

* **Dedicated Audio Thread:** Low-latency MIDI synthesis and audio mixing powered by `cpal`, `rodio`, and `rustysynth`.

## Feature Flags

| Feature | Default | Description |
| :--- | :--- | :--- |
| `archive-7z` | **Yes** | Enables `.7z` archive container support via `wolf-host`. |
| `archive-rar` | **Yes** | Enables `.rar` archive container support via `wolf-host`. |
| `linux-gamepad` | **Yes** | Enables physical gamepad input and rumble on Linux (`gilrs` over `evdev`, requires `libudev` development headers when building on Linux). Windows and macOS read gamepads natively without this feature. |
| `bundled-sample` | No | Bundles sample assets when requested by packaging targets. |

## Running & CLI Usage

```bash
# Launch a game folder
cargo run -p wolf-desktop --release -- path/to/game_directory/

# Launch a compressed archive
cargo run -p wolf-desktop --release -- path/to/game.zip

# Launch the Console Game Shelf
cargo run -p wolf-desktop --release

# Select specific renderer or custom archive key file
cargo run -p wolf-desktop --release -- --renderer software --keys-file keys.toml path/to/game.zip
```

### Packaging a game (`--pack`)

```bash
# Headless: build for the chosen platforms and print where each build went
wolf-desktop --pack path/to/game_directory/ --targets windows,linux,android,web --out ./builds

# Open the shelf on the Export sheet (pick platforms, title, output folder, signing key)
wolf-desktop --pack path/to/game_directory/
wolf-desktop --pack

# Straight from a .zip, .7z or .rar archive: no need to unpack it first
wolf-desktop --pack MyGame.7z --targets all --compress lossless

# 64-bit ARM Windows and Linux builds
wolf-desktop --pack game/ --targets windows,linux --arch arm64

# Offline: read the release files from a folder instead of downloading them
wolf-desktop --pack game/ --targets all --template-dir ./easywolf-release
```

| Flag | Environment | Default |
| :--- | :--- | :--- |
| `--pack [GAME]` | | off. `GAME` is a game **folder** or a `.zip`, `.7z` or `.rar` **archive** of one (unpacked to a temporary folder for the run, deleted after) |
| `--targets LIST` | `EASYWOLF_PACK_TARGETS` | none: opens the Export sheet. `windows,linux,macos,android,web` or `all` |
| `--out DIR` | `EASYWOLF_PACK_OUT` | `EasyWolf-Exports/<game>` on the Desktop, else beside the game |
| `--compress none\|lossless\|balanced\|lossy` | `EASYWOLF_PACK_COMPRESS` | `none`: every file as it is. `lossless` rewrites the `Data/` PNGs smaller without changing a pixel; `balanced` adds a lossless remux of `.ogg` / `.wav` files through `ffmpeg` in the Windows, Linux and macOS builds when it is on the `PATH` (skipped without it); `lossy` also reduces PNGs that are not map or tile sheets to 256 colors. Applied to every target; the game's own folder is never changed |
| `--arch x86_64\|x86\|arm64` | `EASYWOLF_PACK_ARCH` | `x86_64`. The processor of the Windows (`x86_64`, `x86`, `arm64`) and Linux (`x86_64`, `arm64`) runtimes; Linux has no `x86` runtime, so that target fails with a message while the others go on. macOS, Android and Web have one file for all |
| `--template-dir DIR` | `EASYWOLF_TEMPLATE_DIR` | none: templates come from the release. The folder holds the release files by name; a `SHA256SUMS.txt` beside them is checked |
| `--release-tag TAG` | `EASYWOLF_RELEASE_TAG` | the newest GitHub release (offline: the newest cached one) |
| `--android-key PEM` | `EASYWOLF_ANDROID_KEY` | the automatic creator key in `<data home>/easywolf/creator-signing.pem` |
| `--soundfont SF2` | `EASYWOLF_PACK_SOUNDFONT` | none. A SoundFont for the MIDI music of a game whose folder holds none |
| `--include-saves` | `EASYWOLF_PACK_INCLUDE_SAVES` | off: `.sav` files are left out of every build and listed. On, they are packed (Android and Web take only those inside `Data/`) |
| `--config PATH` | `EASYWOLF_PACK_CONFIG` | auto-discovers `easywolf.toml` in the game folder if present. Supplies a custom commercial distribution manifest (`easywolf.toml`) controlling presets, locked/default settings, visible UI items, Quick Actions, Dev HUD, desktop startup window options, and `[controls]` (control mode, WASD movement, key remaps, semantic labels, on-screen button layout, and Quick Actions keys) |
| `--preset full\|commercial\|minimal\|kiosk` | `EASYWOLF_PACK_PRESET` | none (keeps the manifest's `preset`, or unpackaged `full` when no manifest exists). Overrides the distribution preset bundled into `easywolf.toml` |
| `--embed-config` | `EASYWOLF_PACK_EMBED_CONFIG` | off. Embeds `easywolf.toml` inside the Windows `Game.exe` (`RCDATA` resource) and Linux `Game` binary (CRC32-verified footer trailer) instead of writing a loose file; embedded manifests take precedence over loose files at runtime |

Templates are the released `easywolf-windows-x86_64.exe`, `easywolf-windows-x86.exe`, `easywolf-windows-arm64.exe`, `easywolf-linux-x86_64`, `easywolf-linux-arm64`, `easywolf-macos-universal.zip`, `easywolf-android.apk` and `easywolf-web.zip` (the ones `--arch` and `--targets` ask for). They are cached in `$XDG_CACHE_HOME/easywolf/templates/<tag>/` (`~/.cache/...`), `%LOCALAPPDATA%\easywolf\templates\<tag>\` or `~/Library/Caches/easywolf/templates/<tag>/`; nothing is cached before its SHA-256 matches the release's `SHA256SUMS.txt`, and a cached file is used offline as long as it still matches. A release Windows build is a GUI program, but with `--pack` on the command line it attaches to the console of the CMD or PowerShell that started it, so what `--pack` prints appears there (a game started from the Explorer still opens no console). Downloads use rustls with the operating system's trust roots.

On the **Console Shelf**, click selects a game and double-click or `Enter` plays it. A game's menu (right-click) opens its game or saves folder, marks it as a favorite, edits its details or settings, opens the Saves Manager or Patch Manager, or removes it. **Add Game** uses a game where it is: nothing is copied, and removing it only forgets it. `Ctrl+F` / `F2` / `Delete` search, edit and remove. A game's menu and action sheet have **Export / Package...**, and a game folder or `.zip` / `.7z` / `.rar` archive dropped onto the window is offered **Play Game** or **Package for Platforms...**. Archive cards of the shelf can be exported too. The shelf asks GitHub for a newer release when it opens (at most once a day; **Check for Updates Automatically** turns it off) and names it on a line with **View** and **Dismiss**. The Export sheet runs the work on a worker thread and ends with **Open Output Folder**; its processor is `--arch` (or `EASYWOLF_PACK_ARCH`) given with `--pack`.

## Internal Modules

| Module | Purpose |
| :--- | :--- |
| [`main.rs`](src/main.rs), [`launch.rs`](src/launch.rs), [`options.rs`](src/options.rs) | CLI argument parsing, environment inspection, bootstrap |
| [`app`](src/app/mod.rs) ([`input`](src/app/input.rs), [`redraw`](src/app/redraw.rs)), [`engine.rs`](src/engine.rs), [`tick_source.rs`](src/tick_source.rs) | Main event loop, window lifecycle, input handlers, `TickSource::Auto` / VSync watchdog pacing, sub-tick interpolation |
| [`wgpu_presenter.rs`](src/wgpu_presenter.rs), [`overlay_pass.rs`](src/overlay_pass.rs) | Hardware texture uploading, shader presentation, overlay pass |
| [`shelf.rs`](src/shelf.rs) | Interactive console game library shelf, settings UI, the Export sheet and the look for a newer release |
| [`pack.rs`](src/pack.rs), [`templates.rs`](src/templates.rs) | `--pack`: platform targets, compression profiles, distribution manifest (`easywolf.toml`) validation/injection, the packaging run and its worker thread; the release template cache (per `--arch`), HTTPS download and SHA-256 check |
| [`manifest.rs`](src/manifest.rs) | Runtime `easywolf.toml` discovery, per-game `settings.ini` isolation, and `[platform.desktop.window]` startup options |
| [`unpack.rs`](src/unpack.rs) | Unpacks a `.zip`, `.7z` or `.rar` game into a temporary folder for `--pack` and the Export sheet |
| [`input_map.rs`](src/input_map.rs), [`pointer_map.rs`](src/pointer_map.rs) | Keyboard, mouse, and gamepad event translation |
| [`audio.rs`](src/audio.rs), [`cpal_out.rs`](src/cpal_out.rs), [`midi.rs`](src/midi.rs) | The output stream and SoundFont of the shared sound player ([`wolf-native`](../wolf-native/)) |
| [`speech.rs`](src/speech.rs) ([`command`](src/speech/command.rs), [`windows`](src/speech/windows.rs)) | The synthetic voice of `<<MS_VOICE_PLAY`, on its own thread: WinRT on Windows, `say` on macOS, `spd-say` (Speech Dispatcher, run-time only) on Linux |
| [`diagnostics.rs`](src/diagnostics.rs), [`pacing_log.rs`](src/pacing_log.rs) | Runtime telemetry, HUD tabs, and frame pacing logs |

---

## In-Depth Documentation & Packaging

* [**Desktop Quickstart Guide**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html): Step-by-step launch instructions, Steam Deck integration, and controller bindings.
* [**CLI Tools & Diagnostics Reference**](https://mysterken.github.io/EasyWolf/reference/cli_tools.html): Complete command-line flags and environment variables.
* **Standalone Packaging:** Use `wolf-desktop --pack` (no toolchain needed), or `just package-desktop` (`tools/package_desktop.py`, which delegates `--prebuilt` runs to `wolf-desktop --pack`) to assemble standalone Windows, Linux, or macOS distributions.

## Testing & Quality Assurance

```bash
# Run desktop test suites
cargo test -p wolf-desktop
```
