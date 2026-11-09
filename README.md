<div align="center">
  <img src="assets/branding/easywolf_logo.svg" alt="EASYWolf Logo" width="128" height="128">
  <h1>EASYWolf</h1>
  <p><strong>A modern, clean-room, memory-safe Rust engine for WOLF RPG Editor games.</strong></p>

  <p>
    <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License"></a>
    <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.99%2B-orange.svg" alt="Rust Version"></a>
    <a href="#quickstart-matrix"><img src="https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android%20%7C%20Web-success.svg" alt="Platforms"></a>
    <a href="https://mysterken.github.io/EasyWolf/"><img src="https://img.shields.io/badge/docs-public%20portal-informational.svg" alt="Documentation"></a>
  </p>
</div>

---

EASYWolf allows you to play your favorite WOLF RPG Editor games natively on **Windows (x64, x86, ARM64), macOS (Apple Silicon & Intel), Linux (Desktop & Steam Deck), Android, and directly in modern Web Browsers (PWA)** — without Wine, without slow emulators, and with 100% native save compatibility.

> [!NOTE]
> EASYWolf is a game engine runtime (similar to ScummVM or RetroArch). It plays your own legally acquired copy of a game and **ships no game data or copyrighted assets**.

---

## Quickstart Matrix

Download pre-built standalone binaries from the [Releases](https://github.com/Mysterken/EasyWolf/releases) page:

| Platform | Recommended Package | Target Hardware | Setup |
| :--- | :--- | :--- | :--- |
| **Android** | `easywolf-android.apk` | Android 8.0+ phones, tablets, handhelds | Install APK $\to$ tap **Add Game** $\to$ select `.zip` or game folder |
| **Steam Deck** | `easywolf-linux-x86_64.AppImage` | Steam Deck / SteamOS & Desktop Linux | Download $\to$ make executable $\to$ add as Non-Steam Game |
| **Windows** | `easywolf-windows-x86_64.exe` | Windows 10 / 11 (Intel & AMD) | Portable standalone executable (no installer needed) |
| **macOS** | `easywolf-macos-universal.dmg` | Apple Silicon (M1–M4) & Intel Macs | Drag to Applications $\to$ open with game archive |
| **Web Browser** | [Live Web Player](https://mysterken.github.io/EasyWolf/) | Chrome, Edge, Safari, Firefox | Drag & drop any game `.zip` to play instantly in browser |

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
* **F12:** Soft reset back to title screen

### Android
1. Install `easywolf-android.apk` on your device.
2. Tap **Add game**, then select the game's folder or `.zip` file in the system document picker.
3. EasyWolf copies only the game assets required to run into sandboxed app storage and creates a library card with the game's icon.

### Web Browser
* **Online Demo:** Open [https://mysterken.github.io/EasyWolf/](https://mysterken.github.io/EasyWolf/)
* **Drag-and-Drop:** Drag any game `.zip` archive or folder onto the window to boot immediately.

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
<summary><strong>Click to expand build instructions & crate architecture</strong></summary>

### Prerequisites
* [Rust](https://rustup.rs/) **1.99** or newer
* [`just`](https://github.com/casey/just) command runner
* **Linux:** `libasound2-dev`, `libxkbcommon-x11-dev`, `libfontconfig1-dev`, and `pkg-config`
* **Web:** `rustup target add wasm32-unknown-unknown`
* **Android:** Android NDK and `cargo install cargo-apk --locked`

### Workspace Architecture
```text
crates/
├── wolf-parsers   # Stateless binary format parsers (.dat, .mps, .sav, game packages)
├── wolf-core      # Platform-agnostic Event VM, game loop, math, collision
├── wolf-render    # Software rasterizer, font typography, shape drawing
├── wolf-host      # Platform abstraction traits (VFS, audio, input, windowing, shelf)
├── wolf-desktop   # Native desktop runner (WGPU / softbuffer / winit)
├── wolf-web       # WebAssembly runner, WebGL2 presenter, Range streaming, PWA
└── wolf-android   # Android NativeActivity runner, game library launcher
```

### Common Commands
```bash
# Run desktop build with a game
cargo run --release -p wolf-desktop -- path/to/game.zip

# Run local web server with drag-and-drop
just web-drop

# Run all quality gates (formatting, strict clippy lints, unit & tool tests)
just check
```

For complete technical specifications, see the [Documentation Portal](https://mysterken.github.io/EasyWolf/) and [Declarative Kaitai Schemas](docs/public/schemas/README.md).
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
