<div align="center">
  <img src="assets/branding/easywolf_logo.svg" alt="EasyWolf Logo" width="128" height="128">
  <h1>EasyWolf</h1>
  <p><strong>A modern, clean-room, memory-safe Rust engine for WOLF RPG Editor games.</strong></p>

  <p>
    <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License"></a>
    <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.99%2B-orange.svg?logo=rust&logoColor=white" alt="Rust Version"></a>
    <a href="https://github.com/Mysterken/EasyWolf/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Mysterken/EasyWolf/ci.yml?branch=master&label=CI%20Quality%20Gates&logo=github-actions&logoColor=white" alt="CI Quality Gates"></a>
    <a href="https://mysterken.github.io/EasyWolf/"><img src="https://img.shields.io/badge/docs-mdBook%20portal-informational.svg?logo=mdbook&logoColor=white" alt="Documentation Portal"></a>
    <a href="https://mysterken.github.io/EasyWolf/coverage/"><img src="https://img.shields.io/endpoint?url=https%3A%2F%2Fmysterken.github.io%2FEasyWolf%2Fcoverage%2Fbadge.json" alt="Code Coverage"></a>
    <a href="https://github.com/Mysterken/EasyWolf/stargazers"><img src="https://img.shields.io/github/stars/Mysterken/EasyWolf?style=flat&logo=github&label=Stars" alt="GitHub Stars"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases"><img src="https://img.shields.io/github/downloads/Mysterken/EasyWolf/total?logo=github&label=Downloads" alt="GitHub Release Downloads"></a>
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

EasyWolf allows you to play your favorite WOLF RPG Editor games natively on **Windows (x64, x86, ARM64), macOS (Apple Silicon & Intel), Linux (Desktop & Steam Deck), Android, and directly in modern Web Browsers (PWA)** — without Wine, without slow emulators, and with 100% native save compatibility.

> [!NOTE]
> EasyWolf is a game engine runtime (similar to ScummVM or RetroArch). It plays your own legally acquired copy of a game and **ships no game data or copyrighted assets**.

> [!TIP]
> ### 📖 Dedicated Documentation & Developer Portals
> For comprehensive setup guides, architecture deep dives, binary format schemas, and operational manuals, visit the official documentation portal:
>
> **[https://mysterken.github.io/EasyWolf/](https://mysterken.github.io/EasyWolf/)**
>
> | Section | Contents & Key Resources |
> | :--- | :--- |
> | 🚀 [**Tutorials & Quickstart**](https://mysterken.github.io/EasyWolf/tutorials/quickstart.html) | [Desktop Runner](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html), [Android & Handhelds](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html), [Web Browser](https://mysterken.github.io/EasyWolf/tutorials/quickstart_browser.html), [Package Your Game](https://mysterken.github.io/EasyWolf/tutorials/package_your_game.html), and [Building from Source](https://mysterken.github.io/EasyWolf/tutorials/building_from_source.html). |
> | 🛠️ [**How-To Guides**](https://mysterken.github.io/EasyWolf/guides/game_patches.html) | [Overlay Mods & Patches](https://mysterken.github.io/EasyWolf/guides/patches_overlays.html), [Custom SoundFonts](https://mysterken.github.io/EasyWolf/guides/patches_soundfonts.html), [Desktop Packaging](https://mysterken.github.io/EasyWolf/guides/packaging_desktop.html), and [Web & Android Packaging](https://mysterken.github.io/EasyWolf/guides/packaging_mobile_web.html). |
> | 📚 [**Technical Reference**](https://mysterken.github.io/EasyWolf/formats.html) | [CLI Tools Reference](https://mysterken.github.io/EasyWolf/reference/cli_tools.html), [Diagnostics HUD](https://mysterken.github.io/EasyWolf/reference/diagnostics_hud.html), [Format Schemas](https://mysterken.github.io/EasyWolf/schemas/README.html), and [Troubleshooting](https://mysterken.github.io/EasyWolf/guides/troubleshooting.html). |
> | 🔬 [**Architecture & Internals**](https://mysterken.github.io/EasyWolf/architecture.html) | [Event VM Determinism](https://mysterken.github.io/EasyWolf/explanation/internals_core.html), [Software Rasterizer](https://mysterken.github.io/EasyWolf/explanation/internals_render.html), [Audio Synthesis](https://mysterken.github.io/EasyWolf/explanation/semantics_audio.html), and [Performance Benchmarks](https://mysterken.github.io/EasyWolf/benchmarks.html). |
> | 🦀 [**API Reference Hub**](https://mysterken.github.io/EasyWolf/api/) · 📊 [**Code Coverage**](https://mysterken.github.io/EasyWolf/coverage/) | Complete rustdoc crate reference (including `wolf_ui`) and interactive LLVM line-by-line coverage metrics. |

---

## Quickstart Matrix

Download pre-built standalone binaries from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest) or launch in your browser:

| Platform | Recommended Package | Target Hardware | Setup |
| :--- | :--- | :--- | :--- |
| **Android** | [`easywolf-android.apk`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk) | Android 8.0+ phones, tablets, handhelds | Install APK → tap **Add Game** → select `.zip` or game folder |
| **Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | Steam Deck / SteamOS & Desktop Linux | Download → make executable → add as Non-Steam Game |
| **Windows** | [`easywolf-windows-x86_64.zip`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.zip) | Windows 10 / 11 (Intel & AMD) | Portable standalone executable (no installer needed) |
| **macOS** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Apple Silicon (M1–M4) & Intel Macs | Drag to Applications → open with game archive |
| **Web Browser** | [**Live Web Player**](https://mysterken.github.io/EasyWolf/play/) | Chrome, Edge, Safari, Firefox | Drag & drop any game `.zip` to play instantly in browser |

---

## Key Features

* **Direct Archive Playback:** Launch games straight from `.zip`, `.7z`, or `.rar` archives without unzipping files or dealing with Japanese (Shift-JIS) filename errors.
* **Native Cross-Platform Performance:** Runs natively on Windows, Linux, macOS, Android, and web browsers with low memory consumption (< 115 MiB RAM) — no Wine or emulation layer needed.
* **Full Save Compatibility:** Works directly with official Windows `.sav` files. Move your saves freely between PC, Android, and the web player.
* **Non-Destructive Fan Patches:** Apply English and community translation patches by placing a `Patch/` folder beside your game files, keeping original game archives untouched.
* **Gamepads & Touch Controls:** Plug-and-play controller support (Xbox, PlayStation, Switch Pro) on desktop and Android, plus customizable touch controls (virtual D-pad, analog stick, drag-to-walk) for phones and handhelds.
* **Console Game Library:** Browse your installed games with cover art and launch them directly from a unified shelf interface.

---

## How to Play

### Desktop (Windows, macOS, Linux, Steam Deck)

1. Download the standalone executable for your operating system from [Releases](https://github.com/Mysterken/EasyWolf/releases).
2. Launch EasyWolf with your game folder or `.zip` file:
   ```bash
   ./wolf-desktop path/to/game.zip
   ./wolf-desktop path/to/game_folder/
   ```
   *Alternatively, start `wolf-desktop` with no arguments to open the built-in Console Game Shelf Launcher.*

#### Default Desktop Controls
* **Movement:** Arrow keys or the numpad `8` `4` `2` `6`
* **Confirm / Action:** `Z`, `Enter`, or `Space`
* **Cancel / Menu:** `X` or `Escape`
* **Click-to-Move:** Click or tap any walkable tile on screen
* **F1 / F3:** Performance & telemetry HUD overlay
* **F2:** In-game settings modal (audio, display, scaling)
* **F9:** Real-time event execution debugger & variable inspector
* **F12:** Soft reset back to title screen

*See the [Desktop Quickstart Guide](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html) for gamepad bindings, audio buffer tuning, and resolution scaling.*

### Android
1. Install `easywolf-android.apk` (`com.easywolf.engine`, the All-files-access storage release build; standalone restricted builds use `com.easywolf.engine.restricted`) on your device.
2. Tap **Add game**, then select a game folder or `.zip` archive in the system picker (grant All-files-access permission when prompted for direct folder scanning).
3. EasyWolf builds a game library card with the game's imported icon and manages per-game saves and overlay patches.

### Web Browser
* **Online Demo:** Open [https://mysterken.github.io/EasyWolf/play/](https://mysterken.github.io/EasyWolf/play/)
* **Drag-and-Drop:** Drag any game `.zip` archive or folder onto the window to boot immediately.
* **Offline Play:** Install as a PWA in Chrome, Edge, or Safari for offline play without redownloading.

---

## Troubleshooting & Support

For text rendering, audio playback, archive loading, or patching help, jump straight to the focused guides:

* 🔧 [**Troubleshooting & FAQ**](https://mysterken.github.io/EasyWolf/guides/troubleshooting.html) — Font fallback ([Typography](https://mysterken.github.io/EasyWolf/guides/troubleshooting_typography.html)), [Audio Quirks](https://mysterken.github.io/EasyWolf/guides/troubleshooting_audio.html), and [Archive Mounting](https://mysterken.github.io/EasyWolf/guides/troubleshooting_archives.html).
* 🌐 [**Game Patches & Overlays**](https://mysterken.github.io/EasyWolf/guides/game_patches.html) — Applying non-destructive translation overlays and font overrides.

---

## Workspace Architecture & Crate Ecosystem

EasyWolf is engineered as a clean-room, strictly modular Rust workspace. High-level frontends consume the engine through abstract traits, while parsers and simulation logic remain 100% platform-agnostic and `wasm32`-compatible.

```text
crates/
├── wolf-parsers   # Stateless binary deserializers (.dat, .mps, .project, .sav, archives)
├── wolf-core      # Deterministic Event VM, 60 UPS game loop, 32-bit wrapping math, physics
├── wolf-render    # Software rasterizer, typography engine, picture blitter, telemetry HUD
├── wolf-host      # Platform abstraction (VFS overlay, MIDI synthesis, settings, library)
├── wolf-ui        # Compiled Slint UI components (launcher shelf, settings modal, DevHUD)
├── wolf-host-ui   # Slint UI host bridges (launcher controller, settings overlay, DevHUD)
├── wolf-desktop   # Standalone native desktop player (WGPU / softbuffer fallback, winit)
├── wolf-web       # WebAssembly frontend, Canvas / WebGL2, HTTP Range streaming, PWA
├── wolf-android   # Android NativeActivity frontend, Vulkan WGPU / AAudio, touch controls
├── wolf-packer    # Zero-toolchain repacking of a game onto released EasyWolf runtimes
└── wolf-tools     # Headless QA, corpus audit, golden comparison, and map-export CLI binaries
```

| Crate | Responsibilities & Focus | Documentation & API |
| :--- | :--- | :--- |
| [`wolf-parsers`](crates/wolf-parsers/) | Bounds-checked binary deserialization (`binrw`, Kaitai schemas) | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_parsers.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_parsers/) |
| [`wolf-core`](crates/wolf-core/) | Deterministic 60 UPS Event VM, wrapping 32-bit math, PRNG, physics | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_core.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_core/) |
| [`wolf-render`](crates/wolf-render/) | 2D tilemap/sprite rasterizer, typography, picture transforms, HUD | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_render.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_render/) |
| [`wolf-host`](crates/wolf-host/) | Platform traits, VFS overlay, SoundFont synthesis, settings, library | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_host/) |
| [`wolf-ui`](crates/wolf-ui/) | Compiled Slint UI (`LauncherWindow`, `SettingsModal`, `DeveloperHud`) | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_ui/) |
| [`wolf-host-ui`](crates/wolf-host-ui/) | Slint host bridges (launcher shelf, settings modal, developer HUD) | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_host_ui/) |
| [`wolf-desktop`](crates/wolf-desktop/) | Native desktop runtime with diagnostics & settings modal | [📖 Quickstart](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_desktop/) |
| [`wolf-web`](crates/wolf-web/) | WebAssembly runner with drag-and-drop & byte-range streaming | [📖 Internals](https://mysterken.github.io/EasyWolf/explanation/internals_web.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_web/) |
| [`wolf-android`](crates/wolf-android/) | Android runner with game library shelf & virtual touch controls | [📖 Quickstart](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html) · [🦀 API](https://mysterken.github.io/EasyWolf/api/wolf_android/) |
| [`wolf-packer`](crates/wolf-packer/) | Zero-toolchain game repacking onto released runtimes | [📖 Packaging](https://mysterken.github.io/EasyWolf/guides/packaging_desktop.html) |
| [`wolf-tools`](crates/wolf-tools/) | Headless QA audits, fuzzers, golden/bug replay, typography, and benchmarks | [📖 CLI & Audits](https://mysterken.github.io/EasyWolf/guides/contrib_regression.html) |

### Key Developer Commands (`just`)

For complete toolchain prerequisites and building from source on all operating systems, see the [Building from Source Guide](https://mysterken.github.io/EasyWolf/tutorials/building_from_source.html).

| Command | Purpose |
| :--- | :--- |
| `just check` | Runs full quality gates: `fmt`, `clippy -D warnings`, `doc-check`, boundary linter, extra linters, tests, and WASM check |
| `just test-tier1` | Runs the workspace test suite with zero game data (`EASYWOLF_FIXTURES=/nonexistent`), failing on unexpected skips |
| `just setup-samples && just test-samples` | Downloads pinned official sample games (JA 3.736 / EN 3.691) and runs Tier 2 integration tests with zero skips |
| `just audit-corpus` | Executes automated headless VM play-throughs across reference games in `.targets/` |
| `just audit-mem` | Verifies memory stability and ensures steady-state allocations stay within hard ceilings |
| `just fuzz-smoke` | Builds binary parser fuzzers (`fuzz_map`, `fuzz_save`, `fuzz_dx_archive`) and runs smoke checks |
| `just wasm-check` | Verifies type-checking and clippy for the `wasm32-unknown-unknown` target |
| `just coverage` | Generates interactive workspace code coverage reports using `cargo llvm-cov` (`just docs-cov` updates portal HTML) |
| `just docs` | Builds the full documentation portal (mdBook, Web Player, API Hub, coverage) and serves it on `localhost:8080` |

---

## Trademark & Legal Disclaimer

* **WOLF RPG Editor** (WOLF RPG エディター) is software created and owned by **SmokingWOLF / SilverSecond**.
* **EasyWolf is an independent clean-room re-implementation** developed strictly for interoperability, portability, and preservation purposes under European Software Directive (2009/24/EC) Art. 5(3)/6.
* EasyWolf is **NOT** affiliated with, endorsed by, or sponsored by SmokingWOLF or SilverSecond.
* EasyWolf **ships no copyrighted game data, artwork, audio, or game binaries**. Users must supply their own legally acquired game files.
* EasyWolf is a player: it reads a game in memory while it runs and has no tool that writes a game's contents out. Games that use the editor's Pro protection are not supported. Developers who do not want their game played with EasyWolf can say so; see [LEGAL.md](LEGAL.md).

Contributions are welcome within the clean-room rules in [CONTRIBUTING.md](CONTRIBUTING.md).

---

## License

EasyWolf is distributed under the terms of both the **MIT License** and the **Apache License (Version 2.0)**.

See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE) for details, and [CREDITS.md](CREDITS.md) for the people and projects EasyWolf builds on.
