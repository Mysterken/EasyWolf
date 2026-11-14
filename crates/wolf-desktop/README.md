# wolf-desktop

[![Docs](https://img.shields.io/badge/docs-quickstart--desktop-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_desktop/)

> **Standalone desktop player with hardware-accelerated WGPU presentation and console game shelf.**

`wolf-desktop` is the native desktop runner for EasyWolf, supporting **Windows (x64, x86, ARM64), Linux (Desktop & Steam Deck), and macOS (Apple Silicon & Intel)**. It wraps [`wolf_host::EngineHost`](../wolf-host/) in a responsive `winit` window with dual presentation backends: hardware compositing via `wgpu`, and a CPU software fallback via `softbuffer`.

> **Note on Rustdoc Surface:** As a desktop application crate ([`main.rs`](src/main.rs)), `wolf-desktop` keeps internal windowing, CLI parsing, and presenter modules private so downstream host wrappers interact only with [`run`](src/lib.rs) and [`default_window_scale`](src/lib.rs).

---

## Key Features

* 🎮 **Direct Game & Archive Execution:** Launch directly from an uncompressed game directory or `.zip`, `.7z`, or `.rar` archive directly from the archive without copying files out first.
* 🖥️ **Dual Presentation Backends:** `--renderer auto` selects hardware `wgpu` (Vulkan, DirectX 12, Metal) and falls back to CPU `softbuffer` when needed.
* 📚 **Console Game Shelf:** Launch `wolf-desktop` with no arguments to enter the interactive game library browser with box art cards and settings.
* 📊 **In-Game Diagnostics & Settings:**
  * **F1 / F3:** Performance & telemetry HUD overlay (frame time, UPS, active events, memory stats).
  * **F2:** In-game settings modal (audio volume, display resolution, scaling filters).
  * **F9:** Real-time event debugger and variable state inspector.
  * **F12:** Soft reset back to game title screen.
* 🔑 **Custom Key Configs (`keys.toml`):** Supports `--keys-file <PATH>` / `EASYWOLF_KEYS_FILE` plus `--game-passphrase <HEX>`.
* 🎵 **Dedicated Audio Thread:** Low-latency MIDI synthesis and audio mixing powered by `cpal`, `rodio`, and `rustysynth`.

---

## Feature Flags

| Feature | Default | Description |
| :--- | :--- | :--- |
| `archive-7z` | **Yes** | Enables `.7z` archive container support via `wolf-host`. |
| `archive-rar` | **Yes** | Enables `.rar` archive container support via `wolf-host`. |
| `bundled-sample` | No | Bundles sample assets when requested by packaging targets. |

---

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

---

## Internal Modules

| Module | Purpose |
| :--- | :--- |
| [`main.rs`](src/main.rs), [`launch.rs`](src/launch.rs), [`options.rs`](src/options.rs) | CLI argument parsing, environment inspection, bootstrap |
| [`app.rs`](src/app.rs), [`engine.rs`](src/engine.rs) | Main event loop, window lifecycle, frame pacing |
| [`wgpu_presenter.rs`](src/wgpu_presenter.rs), [`overlay_pass.rs`](src/overlay_pass.rs) | Hardware texture uploading, shader presentation, overlay pass |
| [`shelf.rs`](src/shelf.rs) | Interactive console game library shelf and settings UI |
| [`input_map.rs`](src/input_map.rs), [`pointer_map.rs`](src/pointer_map.rs) | Keyboard, mouse, and gamepad event translation |
| [`audio.rs`](src/audio.rs), [`cpal_out.rs`](src/cpal_out.rs), [`midi.rs`](src/midi.rs) | Audio device management, SoundFont loading, and mixing |
| [`diagnostics.rs`](src/diagnostics.rs), [`pacing_log.rs`](src/pacing_log.rs) | Runtime telemetry, HUD tabs, and frame pacing logs |

---

## In-Depth Documentation & Packaging

* 🚀 [**Desktop Quickstart Guide**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html) — Step-by-step launch instructions, Steam Deck integration, and controller bindings.
* 📚 [**CLI Tools & Diagnostics Reference**](https://mysterken.github.io/EasyWolf/reference/cli_tools.html) — Complete command-line flags and environment variables.
* 📦 **Standalone Packaging:** Use `just package-desktop` (or `tools/package_desktop.py`) to assemble standalone Windows, Linux, or macOS distributions.

---

## Testing & Quality Assurance

```bash
# Run desktop test suites
cargo test -p wolf-desktop
```
