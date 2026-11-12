# wolf-desktop

[![Docs](https://img.shields.io/badge/docs-quickstart--desktop-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_desktop/)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-blueviolet.svg)](https://github.com/Mysterken/EasyWolf/releases/latest)

> **Standalone desktop player with hardware-accelerated WGPU presentation and console game shelf.**

`wolf-desktop` is the native desktop runner for EasyWolf, supporting **Windows (x64, x86, ARM64), Linux (Desktop & Steam Deck), and macOS (Apple Silicon & Intel)**. It wraps the core engine in a responsive `winit` window with dual presentation backends: high-performance hardware compositing via `wgpu`, and a resilient CPU software fallback via `softbuffer`.

---

## Key Features

* 🎮 **Direct Game & Archive Execution:** Launch directly from an uncompressed game directory or compressed `.zip`, `.7z`, or `.rar` archive without manual extraction.
* 🖥️ **Dual Presentation Backends:** `--renderer auto` automatically selects hardware `wgpu` (Vulkan, DirectX 12, Metal) or falls back to CPU `softbuffer` on legacy systems or virtual machines.
* 📚 **Console Game Shelf:** Launch `wolf-desktop` with no arguments to enter an interactive game library browser with box art cards and settings.
* 📊 **In-Game Diagnostics & Settings:**
  * **F1 / F3:** Performance & telemetry HUD overlay (frame time, UPS, active events, memory stats).
  * **F2:** In-game settings modal (audio volume, display resolution, scaling filters).
  * **F9:** Real-time event debugger and variable state inspector.
  * **F12:** Soft reset back to game title screen.
* 🎵 **Dedicated Audio Thread:** Zero-stutter MIDI synthesis and audio mixing powered by `cpal`, `rodio`, and `rustysynth`.

---

## Running & CLI Usage

```bash
# Launch a game folder
cargo run -p wolf-desktop --release -- path/to/game_directory/

# Launch a compressed archive
cargo run -p wolf-desktop --release -- path/to/game.zip

# Launch the Console Game Shelf
cargo run -p wolf-desktop --release

# Select specific renderer
cargo run -p wolf-desktop --release -- --renderer software path/to/game.zip
```

---

## Architecture

| Module | Purpose |
| :--- | :--- |
| [`main.rs`](src/main.rs), [`launch.rs`](src/launch.rs) | CLI argument parsing, environment inspection, bootstrap |
| [`app.rs`](src/app.rs) | Main event loop, window lifecycle, frame pacing |
| [`wgpu_presenter.rs`](src/wgpu_presenter.rs) | Hardware texture uploading, shader presentation, overlay pass |
| [`shelf.rs`](src/shelf.rs) | Interactive console game library shelf and settings UI |
| [`input_map.rs`](src/input_map.rs), [`pointer_map.rs`](src/pointer_map.rs) | Keyboard, mouse, and gamepad event translation |
| [`audio.rs`](src/audio.rs), [`midi.rs`](src/midi.rs) | Audio device management, SoundFont loading, and mixing |
| [`diagnostics.rs`](src/diagnostics.rs) | Runtime telemetry, HUD tabs, and FPS monitoring |

---

## In-Depth Documentation

* 🚀 [**Desktop Quickstart Guide**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html) — Step-by-step launch instructions, Steam Deck integration, and controller bindings.
* 📚 [**CLI Tools & Diagnostics Reference**](https://mysterken.github.io/EasyWolf/reference/cli_tools.html) — Complete command-line flags and environment variables.

---

## Testing & Quality Assurance

```bash
# Run desktop test suites
cargo test -p wolf-desktop
```
