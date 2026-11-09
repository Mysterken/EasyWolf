# EASYWolf

[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.99%2B-orange.svg)](https://www.rust-lang.org)
[![Platform](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android%20%7C%20Web-success.svg)](#supported-platforms)

A modern, clean-room, memory-safe Rust implementation of the **WOLF RPG Editor** runtime (`Game.exe`).

EASYWolf allows you to play your favorite WOLF RPG Editor games natively on **Windows (x64, x86, ARM64), macOS (Apple Silicon & Intel), Linux (Desktop & Steam Deck), Android, and directly in modern Web Browsers (PWA)** — without Wine, without slow emulators, and with 100% native save compatibility.

> [!NOTE]
> EASYWolf is a game engine runtime (similar to ScummVM or RetroArch). It plays your own legally acquired copy of a game and **ships no game data or copyrighted assets**.

---

## Highlights

* ⚡ **Pure Native Speed & Safety:** Built from scratch in safe, idiomatic Rust. Features hardware GPU rendering via `wgpu` on desktop and WebGL2 in the browser, with a software rasterizer fallback.
* 🎮 **Portable Single-File Releases:** No installers, no runtime dependencies. Windows ships as standalone `.exe` files, Linux as a double-clickable `.AppImage` (perfect for Steam Deck), and macOS as a universal disk image (`.dmg`).
* 📱 **Dedicated Android Launcher:** Includes a mobile front end with automatic game library scanning, game icons, virtual on-screen gamepad, vibration haptics, and high-DPI aspect scaling.
* 🌐 **Instant Web Streaming & Offline PWA:** Play games directly in the browser. HTTP Range requests stream game files on demand so large games start playing in seconds. Installable as a Progressive Web App (PWA) with offline caching.
* 🎵 **Built-In SoundFont MIDI & Audio:** Pure Rust real-time MIDI synthesis with SoundFont support, plus native Ogg Vorbis, WAV, and MP3 decoding without external audio servers.
* 📦 **Reads Games As The Editor Packages Them:** Plays game folders, ZIP files and the editor's `.wolf` packages straight from memory. It only plays: it never writes a game's contents back out, and it does not support games that use the editor's Pro protection (see [LEGAL.md](LEGAL.md)).
* 💾 **100% Save Interoperability:** Native round-trip compatibility with official `.sav` files. Existing saves from the original Windows `Game.exe` load seamlessly, and saves written by EASYWolf can be loaded back into the original engine.

---

## Supported Platforms

Pre-built binaries are generated for each release on GitHub:

| Platform | Format | Architecture | Notes |
| :--- | :--- | :--- | :--- |
| **Windows 64-bit** | Standalone `.exe` | `x86_64` | Windows 10 / 11 (Intel & AMD) |
| **Windows 32-bit** | Standalone `.exe` | `i686` | Legacy Windows 7 / 8 / 10 |
| **Windows ARM64** | Standalone `.exe` | `aarch64` | Windows on ARM (Snapdragon X Elite, Surface Pro) |
| **Linux x86_64** | Standalone `.AppImage` | `x86_64` | Double-clickable for all Linux distros & Steam Deck |
| **Linux x86_64** | Standalone ELF binary | `x86_64` | Standard Linux binary (requires ALSA) |
| **Linux ARM64** | Standalone ELF binary | `aarch64` | Raspberry Pi 4/5, Linux ARM handhelds |
| **macOS Universal** | Standalone `.dmg` | `universal` | Apple Silicon (M1–M4) & Intel Macs |
| **Android** | Standalone `.apk` | `arm64-v8a` | Android 8.0+ phones, tablets, and handhelds |
| **Web** | Web / PWA `.zip` | `wasm32` | Self-hostable web bundle with offline service worker |

---

## How to Play

### Desktop (Windows, macOS, Linux, Steam Deck)

1. Download the standalone executable for your operating system from the latest Release.
2. Run EASYWolf with your game:
   ```sh
   # Provide a path to a zipped game, or a game folder:
   ./wolf-desktop path/to/game.zip
   ./wolf-desktop path/to/game_folder/
   ```
   *Alternatively, simply place the game's `Data` folder (or `Data.wolf`) in the same directory as `wolf-desktop` and launch it directly.*

   A few games are packaged with a key their creator chose. Such a game plays when you give that key (in hexadecimal) with `--game-passphrase <hex>` or the `EASYWOLF_GAME_PASSPHRASE` environment variable. On Android, put it in a file named `game-passphrase.txt` in the app's files folder (`Android/data/com.easywolf.engine/files/`); the web page asks for it. EASYWolf ships no keys.

#### Default Controls
* **Movement:** Arrow keys or `W` `A` `S` `D`
* **Confirm / Action:** `Z`, `Enter`, or `Space`
* **Cancel / Menu:** `X` or `Escape`
* **Click-to-Move:** Click or tap any walkable tile on screen
* **Diagnostics:** Press `F1` to toggle the performance and telemetry overlay

### Android

1. Download and install `easywolf-<tag>-android.apk` on your device.
2. Open EasyWolf and tap **Add game**. Pick the game's own folder, or a `.zip` or `Data.wolf` file, in the system's file picker. The app asks for no storage permission: it copies only the files the game needs (not `Game.exe`, readmes or editor files) into its own storage, with a progress bar you can cancel. A `.zip` is read once, when you add it: the files the game needs are written to the app's storage like those of a folder, and the game is played from disk after that, so it starts fast and holds no archive in memory. A `.sf2` SoundFont a game carries beside its `Data` folder or in it is copied with the game.
3. The launcher lists your games with their icons and provides touch controls with customizable buttons. Press and hold a game to remove it; its saves are kept.
4. The EasyWolf app follows the phone's auto-rotate in all four rotations, in portrait as well as landscape; an APK packaged with a single game stays in landscape.
5. Games whose music is MIDI play it through the SoundFont of the game if it carries one, else through the one built into the app: microGM by Bruno Lopez (WTFPL 2.0). The **Settings** button of the library opens a screen where you can choose a `.sf2` file of your own as the SoundFont (it is copied into the app's storage, and a game uses the choice when it starts) or go back to the built-in one.

### Web Browser

* **Live Web Demo:** [Play in Browser](https://mysterken.github.io/EasyWolf/) (Drag & drop any `.zip` or game folder)
* **Drag-and-Drop:** Open any hosted EASYWolf web instance, drop a `.zip` archive or folder onto the window, and play immediately.
* **Stream from URL:** Append `?stream=https://example.com/game.zip` to play an online game with byte-range streaming.
* **Install PWA:** On Chrome, Edge, or Safari (iOS "Add to Home Screen"), click the install prompt to save EasyWolf as an offline desktop/mobile app.

---

## Developer Quickstart

### Prerequisites

* [Rust](https://rustup.rs/) **1.99** or newer
* [`just`](https://github.com/casey/just) command runner
* **Linux:** `libasound2-dev`, `libxkbcommon-x11-0` (or `libxkbcommon-x11-dev`), and `pkg-config`
* **Web:** `rustup target add wasm32-unknown-unknown`
* **Android:** Android SDK/NDK and `cargo install cargo-apk --locked`

### Workspace Architecture

```text
crates/
├── wolf-parsers   # Stateless binary format parsers (.dat, .mps, .sav, game packages)
├── wolf-core      # Platform-agnostic Event VM, game loop, math, collision
├── wolf-render    # Software rasterizer, font typography, shape drawing
├── wolf-host      # Platform abstraction traits (VFS, audio, input, windowing)
├── wolf-desktop   # Native desktop runner (WGPU / softbuffer / winit)
├── wolf-web       # WebAssembly runner, WebGL2 presenter, Range streaming, PWA
└── wolf-android   # Android NativeActivity runner, game library launcher
```

### Building & Running from Source

```sh
# Run desktop build with a local game
cargo run --release -p wolf-desktop -- path/to/game.zip

# Run local web server with drag-and-drop
just web-drop

# Run all quality checks (formatting, strict clippy lints, unit & tool tests)
just check
```

---

## Trademark & Legal Disclaimer

* **WOLF RPG Editor** (WOLF RPG エディター) is software created and owned by **SmokingWOLF / SilverSecond**.
* **EASYWolf is an independent clean-room re-implementation** developed strictly for interoperability, portability, and preservation purposes.
* EASYWolf is **NOT** affiliated with, endorsed by, or sponsored by SmokingWOLF or SilverSecond.
* EASYWolf **ships no copyrighted game data, artwork, audio, or game binaries**. Users must supply their own legally acquired game files.
* EASYWolf is a player: it reads a game in memory while it runs and has no tool that writes a game's contents out. Games that use the editor's Pro protection are not supported. Developers who do not want their game played with EASYWolf can say so; see [LEGAL.md](LEGAL.md).

Contributions are welcome within the rules in [CONTRIBUTING.md](CONTRIBUTING.md).

---

## License

EASYWolf is distributed under the terms of both the **MIT License** and the **Apache License (Version 2.0)**.

See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE) for details, and [CREDITS.md](CREDITS.md) for the people and projects EASYWolf builds on.
