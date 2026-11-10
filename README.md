<div align="center">
  <img src="assets/branding/easywolf_logo.svg" alt="EASYWolf Logo" width="128" height="128">
  <h1>EASYWolf</h1>
  <p><strong>A modern, clean-room, memory-safe Rust engine for WOLF RPG Editor games.</strong></p>

  <p>
    <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License"></a>
    <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.99%2B-orange.svg" alt="Rust Version"></a>
    <a href="https://mysterken.github.io/EasyWolf/"><img src="https://img.shields.io/badge/docs-mdBook%20portal-informational.svg" alt="Documentation Portal"></a>
    <a href="https://mysterken.github.io/EasyWolf/play/"><img src="https://img.shields.io/badge/play-live%20web%20player-E65100.svg" alt="Live Web Player"></a>
    <a href="https://mysterken.github.io/EasyWolf/coverage/"><img src="https://img.shields.io/badge/coverage-llvm--cov%20report-success.svg" alt="Code Coverage"></a>
  </p>

  <p>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk"><img src="https://img.shields.io/badge/Android-APK-3DDC84?style=for-the-badge&logo=android&logoColor=white" alt="Download Android APK"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.zip"><img src="https://img.shields.io/badge/Windows-x64-0078D6?style=for-the-badge&logo=windows&logoColor=white" alt="Download Windows Executable"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage"><img src="https://img.shields.io/badge/Linux_/_Steam_Deck-AppImage-171A21?style=for-the-badge&logo=steamdeck&logoColor=white" alt="Download Steam Deck AppImage"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg"><img src="https://img.shields.io/badge/macOS-Universal-000000?style=for-the-badge&logo=apple&logoColor=white" alt="Download macOS DMG"></a>
    <a href="https://mysterken.github.io/EasyWolf/play/"><img src="https://img.shields.io/badge/Play_Online-Web_Player-FF5722?style=for-the-badge&logo=googlechrome&logoColor=white" alt="Play Online in Browser"></a>
  </p>
</div>

---

EASYWolf allows you to play your favorite WOLF RPG Editor games natively on **Windows (x64, x86, ARM64), macOS (Apple Silicon & Intel), Linux (Desktop & Steam Deck), Android, and directly in modern Web Browsers (PWA)** — without Wine, without slow emulators, and with 100% native save compatibility.

> [!NOTE]
> EASYWolf is a game engine runtime (similar to ScummVM or RetroArch). It plays your own legally acquired copy of a game and **ships no game data or copyrighted assets**.

---

## Quickstart Matrix

Download pre-built standalone binaries from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest) or launch in your browser:

| Platform | Recommended Package | Target Hardware | Setup |
| :--- | :--- | :--- | :--- |
| **Android** | [`easywolf-android.apk`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk) | Android 8.0+ phones, tablets, handhelds | Install APK $\to$ tap **Add Game** $\to$ select `.zip` or game folder |
| **Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | Steam Deck / SteamOS & Desktop Linux | Download $\to$ make executable $\to$ add as Non-Steam Game |
| **Windows** | [`easywolf-windows-x86_64.zip`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.zip) | Windows 10 / 11 (Intel & AMD) | Portable standalone executable (no installer needed) |
| **macOS** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Apple Silicon (M1–M4) & Intel Macs | Drag to Applications $\to$ open with game archive |
| **Web Browser** | [**Live Web Player**](https://mysterken.github.io/EasyWolf/play/) | Chrome, Edge, Safari, Firefox | Drag & drop any game `.zip` to play instantly in browser |

---

## Key Features for Gamers

* ⚡ **Pure Native Speed & Rock-Solid Stability:** Zero Wine latency, zero DirectDraw memory leaks. Runs complex games in **< 180 MiB RAM** with steady-state 60 FPS locked pacing.
* 💾 **100% Save Interoperability:** Seamless round-trip compatibility with official `.sav` files. Move your save files back and forth between PC and your phone at any time.
* 🌐 **Instant Web Streaming (PWA):** Play games directly in your browser. Games start playing in seconds thanks to byte-range streaming, with full offline PWA caching.
* 📱 **Console Shelf Launcher for Mobile:** Features automatic game library scanning, box art display, touch D-pad & dynamic joystick controls, and vibration haptics.
* 🌐 **Non-Destructive Translation Patches:** Play fan-translated games by dropping a `Patch/` folder without modifying or corrupting original Japanese game archives.
* 🎵 **Built-In SoundFont MIDI Synthesis:** Studio-quality MIDI playback powered by `rustysynth` on a dedicated audio thread, supporting custom `.sf2` SoundFonts.

---

## How to Play

### Desktop (Windows, macOS, Linux, Steam Deck)

1. Download the standalone executable for your operating system from [Releases](https://github.com/Mysterken/EasyWolf/releases).
2. Launch EASYWolf with your game folder or `.zip` file:
   ```bash
   ./wolf-desktop path/to/game.zip
   ./wolf-desktop path/to/game_folder/
   ```
   *Alternatively, start `wolf-desktop` with no arguments to open the built-in Console Game Shelf Launcher.*

#### Default Desktop Controls
* **Movement:** Arrow keys or `W` `A` `S` `D`
* **Confirm / Action:** `Z`, `Enter`, or `Space`
* **Cancel / Menu:** `X` or `Escape`
* **Click-to-Move:** Click or tap any walkable tile on screen
* **F1:** Performance & telemetry HUD overlay
* **F2:** Toggle mini FPS display
* **F9:** Real-time event debugger & variable inspector
* **F12:** Soft reset back to title screen

### Android
1. Install `easywolf-android.apk` on your device.
2. Tap **Add game**, then select the game's folder or `.zip` file in the system document picker.
3. EasyWolf copies only the game assets required to run into sandboxed app storage and creates a library card with the game's icon.

### Web Browser
* **Online Demo:** Open [https://mysterken.github.io/EasyWolf/play/](https://mysterken.github.io/EasyWolf/play/)
* **Drag-and-Drop:** Drag any game `.zip` archive or folder onto the window to boot immediately.
* **Offline Play:** Install as a PWA in Chrome, Edge, or Safari for offline play without redownloading.

---

## Gamer FAQ

<details>
<summary><strong>Can I use my existing Windows save files on Android or Web?</strong></summary>

**Yes, 100%!** EASYWolf uses the identical binary save format as official Windows `Game.exe`. You can copy your `Save*.sav` files between Windows, Android, Linux, and the Web runner, and your story progression, inventory, and location will load seamlessly.
</details>

<details>
<summary><strong>How do I apply an English or localized fan patch?</strong></summary>

EASYWolf supports **non-destructive overlay patching**. Place your translated files in a folder named `Patch/` directly beside the game's `Data/` folder. EASYWolf automatically prioritizes files in `Patch/` without modifying your original game files.
</details>

<details>
<summary><strong>Are Bluetooth and USB gamepads supported?</strong></summary>

**Yes.** Standard USB and Bluetooth game controllers (Xbox, DualShock/DualSense, Switch Pro, 8BitDo) are recognized automatically on Desktop, Android, and Web.
</details>

<details>
<summary><strong>How do I use a custom MIDI SoundFont?</strong></summary>

Place your favorite `.sf2` file (such as `FluidR3_GM.sf2` or `SC-55.sf2`) in the game directory named `default.sf2`. On Android, tap **Settings $\to$ SoundFont** in the launcher library to pick your custom SoundFont.
</details>

---

## Developer & Architecture Guide

<details>
<summary><strong>Click to expand build instructions, workspace architecture & contributor guide</strong></summary>

### Prerequisites
* [Rust](https://rustup.rs/) **1.99** or newer
* [`just`](https://github.com/casey/just) command runner
* **Linux:** `libasound2-dev`, `libxkbcommon-x11-dev`, `libfontconfig1-dev`, and `pkg-config`
* **Web:** `rustup target add wasm32-unknown-unknown`
* **Android:** Android NDK (r25+) and `cargo install cargo-apk --locked`

### Workspace Architecture

```text
crates/
├── wolf-parsers   # Stateless binary format parsers (.dat, .mps, .project, .sav, wolf archives)
├── wolf-core      # Platform-agnostic Event VM, 60 UPS game loop, integer math, collision physics
├── wolf-render    # Software rasterizer, font layout engine, picture transforms, WGPU presenter
├── wolf-host      # Platform abstraction traits (VFS, audio, input, windowing, shelf launcher)
├── wolf-desktop   # Native desktop frontend (WGPU hardware / softbuffer fallback, winit)
├── wolf-web       # WebAssembly frontend, WebGL2 presenter, HTTP Range streaming, PWA worker
└── wolf-android   # Android NativeActivity frontend, game library shelf, touch & gamepad input
```

| Crate | Responsibilities | Target Platforms | Dependencies |
| :--- | :--- | :--- | :--- |
| `wolf-parsers` | Zero-allocation binary deserialization (`binrw`, Kaitai `.ksy`) | Cross-platform | `binrw`, `encoding_rs` |
| `wolf-core` | Pure deterministic Event VM, wrapping 32-bit math, PRNG | Cross-platform | `wolf-parsers`, `bitflags` |
| `wolf-render` | 2D tilemap and sprite rasterizer, typography, picture blitting | Cross-platform | `image`, `ttf-parser`, `fontdue` |
| `wolf-host` | Platform abstraction (VFS overlay, MIDI audio, windowing) | Cross-platform | `rodio`, `rustysynth`, `winit` |
| `wolf-desktop` | High-performance desktop player with hotkeys & HUD | Windows, Linux, macOS | `wolf-host`, `wgpu` |
| `wolf-web` | In-browser player with drag-and-drop & byte streaming | WebAssembly (wasm32) | `wolf-host`, `wasm-bindgen` |
| `wolf-android` | Android runner with document picker & touch controls | Android (aarch64) | `wolf-host`, `ndk-glue`, `oboe` |

### Key Development Recipes (`just`)

| Command | Purpose |
| :--- | :--- |
| `just check` | Runs all local quality gates: `fmt`, `clippy -D warnings`, `test`, `lint-boundaries`, `doc-check` |
| `just audit-corpus` | Runs autonomous 600-tick headless VM play-throughs across reference games |
| `just audit-mem` | Runs memory leak audits ensuring steady-state allocations remain bounded under 180 MiB |
| `just fuzz-smoke` | Runs binary parser fuzzers (`cargo-fuzz`) against corrupted `.dat` and `.mps` archives |
| `just web-drop` | Builds and launches local WebAssembly development server with drag-and-drop support |
| `just cov` | Generates interactive HTML source code coverage report using `cargo llvm-cov` |

### Diagnostic Hotkeys & Logging

When running `wolf-desktop`, the following runtime controls are available:
* **F1:** Performance & telemetry HUD overlay (frame time, UPS, active event count)
* **F2:** Toggle mini FPS display in titlebar/overlay
* **F9:** Open real-time event execution debugger and inspect variable state
* **F12:** Soft reset VM back to title screen
* **Logging:** Filter logs using the `EASYWOLF_LOG` environment variable:
  ```bash
  EASYWOLF_LOG=trace,wolf_core=debug cargo run -p wolf-desktop -- path/to/game.zip
  ```

### Developer Links
* 📖 [**Documentation Portal**](https://mysterken.github.io/EasyWolf/) — Complete user and technical guides.
* 🕹️ [**Live Web Player**](https://mysterken.github.io/EasyWolf/play/) — Instant browser runtime.
* 🦀 [**Rustdoc API Reference**](https://mysterken.github.io/EasyWolf/api/) — Complete API documentation for all workspace crates.
* 📊 [**Code Coverage Report**](https://mysterken.github.io/EasyWolf/coverage/) — Interactive line-by-line coverage metrics.
* 🔬 [**Codebase Internals Deep Dive**](docs/public/codebase_internals.md) — Event VM loop, rasterizer, and opcode dispatch.
* 🛠️ [**Contributing & Debugging Workflow**](docs/public/contributing_workflow.md) — How to add opcodes, tests, and run audits.
* 📐 [**Declarative Kaitai Schemas**](docs/public/schemas/README.md) — Binary file format specifications.
* 🗺️ [**Milestone Roadmap**] — Master implementation and feature status matrix.
</details>

---

## Trademark & Legal Disclaimer

* **WOLF RPG Editor** (WOLF RPG エディター) is software created and owned by **SmokingWOLF / SilverSecond**.
* **EASYWolf is an independent clean-room re-implementation** developed strictly for interoperability, portability, and preservation purposes under European Software Directive (2009/24/EC) Art. 5(3)/6.
* EASYWolf is **NOT** affiliated with, endorsed by, or sponsored by SmokingWOLF or SilverSecond.
* EASYWolf **ships no copyrighted game data, artwork, audio, or game binaries**. Users must supply their own legally acquired game files.
* EASYWolf is a player: it reads a game in memory while it runs and has no tool that writes a game's contents out. Games that use the editor's Pro protection are not supported. Developers who do not want their game played with EASYWolf can say so; see [LEGAL.md](LEGAL.md).

Contributions are welcome within the clean-room rules in [CONTRIBUTING.md](CONTRIBUTING.md).

---

## License

EASYWolf is distributed under the terms of both the **MIT License** and the **Apache License (Version 2.0)**.

See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE) for details, and [CREDITS.md](CREDITS.md) for the people and projects EASYWolf builds on.
