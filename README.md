<div align="center">
  <h1><img src="docs/public/images/banner.png" alt="EasyWolf: play WOLF RPG Editor games on Android, Linux, Windows, macOS and the web. Free and open source." width="100%"></h1>

  <p>
    <a href="https://mysterken.github.io/EasyWolf/play/"><img src="https://img.shields.io/badge/Play_Online-Web_Player-FF5722?style=for-the-badge&logoColor=white&logo=googlechrome" alt="Play Online in Browser"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.exe"><img src="https://img.shields.io/badge/Windows-x64-0078D6?style=for-the-badge&logoColor=white&logo=windows" alt="Download for Windows"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk"><img src="https://img.shields.io/badge/Android-APK-3DDC84?style=for-the-badge&logoColor=white&logo=android" alt="Download Android APK"></a>
    <br>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage"><img src="https://img.shields.io/badge/Linux_/_Steam_Deck-AppImage-171A21?style=for-the-badge&logoColor=white&logo=steamdeck" alt="Download AppImage for Linux and Steam Deck"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg"><img src="https://img.shields.io/badge/macOS-Universal-000000?style=for-the-badge&logoColor=white&logo=apple" alt="Download macOS DMG"></a>
  </p>

  <p>
    <a href="https://github.com/Mysterken/EasyWolf/actions/workflows/ci.yml"><img src="https://github.com/Mysterken/EasyWolf/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI Status"></a>
    <a href="https://www.codefactor.io/repository/github/mysterken/easywolf"><img src="https://www.codefactor.io/repository/github/mysterken/easywolf/badge/master" alt="CodeFactor Grade"></a>
    <a href="https://mysterken.github.io/EasyWolf/coverage/"><img src="https://img.shields.io/endpoint?url=https%3A%2F%2Fmysterken.github.io%2FEasyWolf%2Fcoverage%2Fbadge.json" alt="Code Coverage"></a>
    <a href="https://mysterken.github.io/EasyWolf/"><img src="https://img.shields.io/badge/docs-online-informational?logo=mdbook&logoColor=white" alt="Documentation"></a>
    <br>
    <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License"></a>
    <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.101%2B-orange?logo=rust&logoColor=white" alt="Rust Version"></a>
    <a href="https://github.com/Mysterken/EasyWolf/releases"><img src="https://img.shields.io/github/downloads/Mysterken/EasyWolf/total?logo=github&label=downloads" alt="Release Downloads"></a>
    <a href="https://github.com/Mysterken/EasyWolf/stargazers"><img src="https://img.shields.io/github/stars/Mysterken/EasyWolf?style=flat&logo=github&label=stars" alt="GitHub Stars"></a>
  </p>
</div>

---

EasyWolf runs WOLF RPG Editor games natively on **Windows (x64, x86, ARM64)**, **macOS (Apple Silicon and Intel)**, **Linux (Desktop and Steam Deck)**, **Android**, and modern **web browsers** without Wine or emulation, and reads and writes the same `.sav` save files as the original Windows player.

> [!IMPORTANT]
> **Current state: first release.** Whole playthroughs are mostly untested, so a game can stop or misbehave later on. Keep copies of your saves. The macOS version has not been tested yet, and games that use the editor's Pro protection are not supported. Details are in the [release notes](https://github.com/Mysterken/EasyWolf/releases/latest).

> [!NOTE]
> EasyWolf is a game engine runtime (like ScummVM or RetroArch). It runs your own legally acquired copy of a game, and its releases ship no game data or copyrighted assets.

## Screenshots

| Game library | A game running |
| :---: | :---: |
| ![The EasyWolf game library on a computer, listing the English and Japanese sample games](docs/public/images/library.png) | ![The sample game running in EasyWolf, showing the hero standing on the village map](docs/public/images/game.png) |
| **Settings** | **Web player** |
| ![The EasyWolf settings window, open on the Display tab](docs/public/images/settings.png) | ![The sample game running in the EasyWolf web player in a browser, showing a conversation with a character](docs/public/images/web-player.png) |

*Sample game of WOLF RPG Editor, by SmokingWOLF*

| Android library | In game on Android |
| :---: | :---: |
| ![The EasyWolf game library on an Android phone, showing one sample game](docs/public/images/android-library.png) | ![The sample game on an Android phone, showing a conversation, with the on-screen controls on both sides](docs/public/images/android-game.png) |
| **Touch layout editor** | |
| ![The touch layout editor over the paused sample game, in landscape](docs/public/images/android-editor.png) | |

*Sample game of WOLF RPG Editor, by SmokingWOLF*

## Documentation Portal

Browse the full documentation at **[https://mysterken.github.io/EasyWolf/](https://mysterken.github.io/EasyWolf/)**:

| Section | What You Will Find |
| :--- | :--- |
| [**Tutorials & Quickstarts**](https://mysterken.github.io/EasyWolf/tutorials/quickstart.html) | [Web Browser](https://mysterken.github.io/EasyWolf/tutorials/quickstart_browser.html), [Desktop](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html), [Android & Handhelds](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html), [Package Your Game](https://mysterken.github.io/EasyWolf/tutorials/package_your_game.html), and [Building from Source](https://mysterken.github.io/EasyWolf/tutorials/building_from_source.html). |
| [**How-To Guides**](https://mysterken.github.io/EasyWolf/guides/game_patches.html) | [Commercial Packaging (`easywolf.toml`)](https://mysterken.github.io/EasyWolf/guides/packaging_commercial_config.html), [Overlay Mods & Patches](https://mysterken.github.io/EasyWolf/guides/patches_overlays.html), [Custom SoundFonts](https://mysterken.github.io/EasyWolf/guides/patches_soundfonts.html), and [Troubleshooting](https://mysterken.github.io/EasyWolf/guides/troubleshooting.html). |
| [**Technical Reference**](https://mysterken.github.io/EasyWolf/formats.html) | [CLI Tools](https://mysterken.github.io/EasyWolf/reference/cli_tools.html), [Diagnostics HUD](https://mysterken.github.io/EasyWolf/reference/diagnostics_hud.html), [Binary Format Schemas](https://mysterken.github.io/EasyWolf/schemas/README.html), and [API Reference Hub](https://mysterken.github.io/EasyWolf/api/). |
| [**Architecture & Deep Dives**](https://mysterken.github.io/EasyWolf/architecture.html) | [Event VM](https://mysterken.github.io/EasyWolf/explanation/internals_core.html), [2D Rasterizer](https://mysterken.github.io/EasyWolf/explanation/internals_render.html), [Audio Synthesis](https://mysterken.github.io/EasyWolf/explanation/semantics_audio.html), [Benchmarks](https://mysterken.github.io/EasyWolf/benchmarks.html), and [Code Coverage](https://mysterken.github.io/EasyWolf/coverage/). |

## Downloads

Download pre-built binaries from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest) or play directly in a browser:

| Platform | Recommended Download | Target Hardware | Quick Setup |
| :--- | :--- | :--- | :--- |
| **Android** | [`easywolf-android.apk`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk) | Android 8.0+ phones, tablets, handhelds | Install APK, tap **Add Game**, select a `.zip` or game folder |
| **Steam Deck / Linux** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | SteamOS and Desktop Linux | Mark executable (Properties → Executable or `chmod +x`) and launch |
| **Windows** | [`easywolf-windows-x86_64.exe`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.exe) | Windows 10 / 11 (x64) | No installation: open it, or drop your game folder onto it |
| **macOS** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Apple Silicon (M1–M4) and Intel Macs | Open DMG, copy `wolf-desktop`, and run it or drop a game on it |
| **Web Browser** | [**Live Web Player**](https://mysterken.github.io/EasyWolf/play/) | Chrome, Edge, Safari, Firefox | Drag and drop a game `.zip` or folder onto the page |

On Linux, EasyWolf needs glibc 2.35 or newer (Ubuntu 22.04). The AppImage brings the X11 keyboard library. The other Linux downloads need it installed: `libxkbcommon-x11-0` on Debian and Ubuntu, `libxkbcommon-x11` on Fedora and Arch.

Releases after 0.1.0 carry a signed record of the build that made each file. With the [GitHub CLI](https://cli.github.com/), check a download before you run it:

```bash
gh attestation verify easywolf-windows-x86_64.exe --repo Mysterken/EasyWolf
```

## Key Capabilities

- **Direct archive playback:** Open games directly from `.zip`, `.7z`, or `.rar` archives without extracting files or running into Shift-JIS filename corruption.

- **Native cross-platform execution:** Runs directly on Windows, Linux, macOS, Android, and WebAssembly with a low memory footprint (under 90 MiB for the official sample game in software mode) and hardware GPU rendering where available.

- **The original save files:** Reads and writes standard WOLF RPG `.sav` files. Moving saves between Windows `Game.exe` and EasyWolf has not been proven over long play, so keep a copy first. For some games, mostly v3, a save from a game you started in EasyWolf opens only in EasyWolf.

- **Menus in English and Japanese:** EasyWolf's own menus follow your device's language. The Japanese text is not checked by a native speaker yet, and [corrections are welcome](docs/public/guides/translating.md).

- **Non-destructive patches:** Place a `Patch/` folder beside your game to apply translations, custom fonts, or asset mods without modifying original archives.

- **Controllers and customizable touch controls:** Plug-and-play Xbox, PlayStation, Switch Pro, and handheld gamepad support, plus per-game gamepad remapping and a live in-game touch layout editor on Android.

- **Zero-toolchain game packaging:** Package any WOLF RPG game into standalone Windows, Linux, macOS, Android APK, and Web builds directly from the desktop app (`Export / Package...` or `wolf-desktop --pack`).

## Quick Start

### Desktop (Windows, macOS, Linux, Steam Deck)

1. Download the binary for your system from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest).
2. Double-click `wolf-desktop` to open the library shelf, or pass a game folder or archive on the command line:

```bash
./wolf-desktop path/to/game.zip
./wolf-desktop path/to/game_folder/
```

In the library, **Add Game** adds a game where it is, without copying it. Double-click a game to play it, right-click it for its menu (folders, favorite, details, settings, saves, patches, remove), and press `Ctrl+F` (`Cmd+F`) to search. A sidebar lists all, recent and favorite games, and the covers can be switched to a sortable list.

Default desktop controls:

- **Move:** Arrow keys or numpad `8`, `4`, `2`, `6`
- **Confirm / Interact:** `Z`, `Enter`, or `Space`
- **Cancel / Menu:** `X`, `Escape`, or `Backspace`
- **Sub / Dash:** `C` or `Shift`
- **Click-to-Move:** Click any walkable tile on screen
- **F2:** Open or close Settings (audio, display, controls)
- **Page Up / Page Down:** Message history / Save anywhere (keep this exact moment and come back to it)
- **F4 / F11:** Cycle window scale / toggle fullscreen
- **F5 (or `` ` ``):** Hold or toggle fast-forward
- **F1 / F3 / F7 / F8 / F9:** Diagnostics HUD (requires **Developer Mode** under `Settings → System`)
- **F12:** Soft reset to the title screen

See the [Desktop Quickstart](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html) for gamepad layout options, save paths, and software rendering fallback.

### Android

1. Install `easywolf-android.apk` (`com.easywolf.engine`) on your phone, tablet, or handheld.
2. Tap **Add Game** and select a game folder or `.zip` / `.7z` / `.rar` archive (or drop games into `EasyWolf/Games/` when All-files access is enabled).
3. Tap the game card to play. Press the Android **Back** button or swipe three fingers down to open Settings, customize your on-screen touch layout, or remap controller buttons. A game's sheet can also add it to the **Home screen**, an icon that starts that game directly.

See the [Android Quickstart](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html) for all touch gestures, presets, and save backup steps.

### Web Browser

1. Open [https://mysterken.github.io/EasyWolf/play/](https://mysterken.github.io/EasyWolf/play/).
2. Drag a game `.zip` archive or folder onto the page to start playing immediately.
3. Install the page as a web app in Chrome, Edge, or Safari to play offline.

For help with fonts, audio, archives, or translation mods, see [Troubleshooting](https://mysterken.github.io/EasyWolf/guides/troubleshooting.html) and [Game Patches & Overlays](https://mysterken.github.io/EasyWolf/guides/game_patches.html).

## Workspace Architecture

EasyWolf is organized as a modular Rust workspace. Parsers and game simulation stay platform-agnostic and `wasm32`-compatible, while frontends connect through traits in `wolf-host`.

```text
crates/
├── wolf-parsers   # Stateless binary parsers (.dat, .mps, .project, .sav, archives)
├── wolf-core      # Deterministic 60 UPS Event VM, 32-bit wrapping math, collision physics
├── wolf-render    # Software and WGPU 2D rasterizer, typography engine, picture blitter
├── wolf-video     # Ogg Theora, H.264 MP4 and AVI video decoders and player
├── wolf-host      # Platform traits, VFS overlay, MIDI synthesis, settings, library, custom controls
├── wolf-text      # The text of menus and messages, one table per language
├── wolf-ui        # Compiled Slint UI components (launcher, settings modal, touch editor, DevHUD)
├── wolf-host-ui   # Slint host bridges connecting wolf-ui to frontends
├── wolf-native    # What the desktop and Android players share: the sound player
├── wolf-desktop   # Native desktop player (winit, WGPU / softbuffer)
├── wolf-web       # WebAssembly player (Canvas / WebGL2, HTTP Range streaming, PWA)
├── wolf-android   # Android NativeActivity player (Vulkan WGPU, AAudio, touch & gamepad controls)
├── wolf-packer    # Zero-toolchain repacking onto released EasyWolf runtimes
└── wolf-tools     # Headless QA, fuzzers, golden comparison, and map-export CLI binaries
```

| Crate | Focus | Docs & API |
| :--- | :--- | :--- |
| [`wolf-parsers`](crates/wolf-parsers/) | Bounds-checked binary parsing (`binrw`, Kaitai `.ksy` schemas) | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_parsers.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_parsers/) |
| [`wolf-core`](crates/wolf-core/) | 60 UPS Event VM, wrapping 32-bit math, PRNG, physics | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_core.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_core/) |
| [`wolf-render`](crates/wolf-render/) | 2D tilemap/sprite rasterizer, typography, picture transforms | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_render.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_render/) |
| [`wolf-video`](crates/wolf-video/) | Pure-Rust video decoders (`.ogv`, `.mp4`, `.avi`) and their player | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_video/) |
| [`wolf-host`](crates/wolf-host/) | Platform traits, VFS overlay, SoundFont synth, settings, library | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_host/) |
| [`wolf-text`](crates/wolf-text/) | The text of menus and messages, one table per language | [API](https://mysterken.github.io/EasyWolf/api/wolf_text/) |
| [`wolf-ui`](crates/wolf-ui/) | Compiled Slint UI (`LauncherWindow`, `SettingsModal`, `DeveloperHud`) | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_ui/) |
| [`wolf-host-ui`](crates/wolf-host-ui/) | Slint host bridges for launcher, settings, editor, and DevHUD | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_host.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_host_ui/) |
| [`wolf-native`](crates/wolf-native/) | The sound player of the desktop and Android apps | [API](https://mysterken.github.io/EasyWolf/api/wolf_native/) |
| [`wolf-desktop`](crates/wolf-desktop/) | Native desktop runtime with settings modal and packager | [Quickstart](https://mysterken.github.io/EasyWolf/tutorials/quickstart_desktop.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_desktop/) |
| [`wolf-web`](crates/wolf-web/) | WebAssembly player with drag-and-drop and byte-range streaming | [Internals](https://mysterken.github.io/EasyWolf/explanation/internals_web.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_web/) |
| [`wolf-android`](crates/wolf-android/) | Android player with library shelf, touch editor, and gamepads | [Quickstart](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html) · [API](https://mysterken.github.io/EasyWolf/api/wolf_android/) |
| [`wolf-packer`](crates/wolf-packer/) | Zero-toolchain game repacking onto released runtimes | [Packaging Guide](https://mysterken.github.io/EasyWolf/guides/packaging_desktop.html) |
| [`wolf-tools`](crates/wolf-tools/) | Headless audits, fuzzers, golden/bug replay, and benchmarks | [Testing Guide](https://mysterken.github.io/EasyWolf/guides/contrib_regression.html) |

### Common Developer Commands (`just`)

See [Building from Source](https://mysterken.github.io/EasyWolf/tutorials/building_from_source.html) for full prerequisites and platform setup.

| Command | Purpose |
| :--- | :--- |
| `just check` | Runs all quality gates: `fmt-check`, `lint`, `lint-lib`, `doc-check`, `lint-boundaries`, `lint-complexity`, `lint-extra`, `test-fast`, `test-tools`, and `wasm-check` |
| `just test-tier1` | Runs the workspace tests with no external game data (`EASYWOLF_FIXTURES=/nonexistent`), failing on unexpected skips |
| `just setup-samples && just test-samples` | Downloads pinned official sample games (JA 3.736 / EN 3.691 / JA 2.24) and runs Tier 2 integration tests with zero skips |
| `just lint-docs` | Checks public documentation hygiene and relative Markdown links |
| `just audit-mem` | Checks steady-state memory stability against allocation ceilings |
| `just fuzz-smoke` | Builds binary parser fuzzers (`fuzz_map`, `fuzz_save`, `fuzz_dx_archive`, `fuzz_savestate`) and runs smoke checks |
| `just wasm-check` | Runs `cargo check` and `clippy` for `wasm32-unknown-unknown` |
| `just coverage` | Generates line-by-line workspace coverage reports with `cargo llvm-cov` |
| `just docs` | Builds the documentation portal (mdBook, Web Player, API Hub, coverage) and serves it on `localhost:8080` |

## Trademark & Legal Disclaimer

- **WOLF RPG Editor** (WOLF RPG エディター) is software created and owned by **SmokingWOLF / SilverSecond**.
- **EasyWolf is an independent clean-room behavioral implementation** developed for interoperability, portability, and preservation under European Software Directive (2009/24/EC) Art. 5(3)/6.
- EasyWolf is **not** affiliated with, endorsed by, or sponsored by SmokingWOLF or SilverSecond.
- EasyWolf **releases ship no copyrighted game data, artwork, audio, or game binaries**. You must supply your own legally acquired game files. The screenshots in this repository show only the official sample game (see [LEGAL.md](LEGAL.md)).
- EasyWolf is a player: it reads a game in memory while running and includes no tool to extract a game's contents. Games using the editor's Pro protection are not supported. Developers who do not want their game played with EasyWolf can opt out; see [LEGAL.md](LEGAL.md).

Contributions are welcome under the clean-room rules in [CONTRIBUTING.md](CONTRIBUTING.md).

## License

EasyWolf is dual-licensed under the **MIT License** and the **Apache License (Version 2.0)**.

See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE) for license terms, and [CREDITS.md](CREDITS.md) for the libraries and projects EasyWolf builds on.

<a href="https://slint.dev"><img src="assets/branding/made_with_slint.png" alt="Made with Slint" width="140"></a>
