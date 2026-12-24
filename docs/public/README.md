# EasyWolf Documentation

EasyWolf plays **WOLF RPG Editor** games natively on Windows, Linux, Steam Deck, macOS, Android, and web browsers without Wine or emulation.

> [!IMPORTANT]
> **Current state: first release.** Whole playthroughs are mostly untested, so a game can stop or misbehave later on. Keep copies of your saves. The macOS version has not been tested yet, and games that use the editor's Pro protection are not supported. Details are in the [release notes](https://github.com/Mysterken/EasyWolf/releases/latest).

> [!NOTE]
> EasyWolf is an independent clean-room behavioral implementation written in Rust. It ships no game files and is not affiliated with or endorsed by SmokingWOLF or SilverSecond.

## Screenshots

| Game library | A game running |
| :---: | :---: |
| ![The EasyWolf game library on a computer, listing the English and Japanese sample games](images/library.png) | ![The sample game running in EasyWolf, showing the hero standing on the village map](images/game.png) |
| **Settings** | **Web player** |
| ![The EasyWolf settings window, open on the Display tab](images/settings.png) | ![The sample game running in the EasyWolf web player in a browser, showing a conversation with a character](images/web-player.png) |

*Sample game of WOLF RPG Editor, by SmokingWOLF*

<!--
Android pictures, still to be added. Save them as
  images/android-library.png   (the game library)
  images/android-game.png      (a game running, with touch controls)
  images/android-editor.png    (the touch layout editor)
with the sample game only, then move the block below out of this comment.

| Android library | In game | Touch layout editor |
| :---: | :---: | :---: |
| ![The EasyWolf game library on an Android phone](images/android-library.png) | ![The sample game on Android with on-screen touch controls](images/android-game.png) | ![The touch layout editor over the sample game on Android](images/android-editor.png) |

*Sample game of WOLF RPG Editor, by SmokingWOLF*
-->

## Choose Your Path

| Goal | Start Here |
| :--- | :--- |
| **Play a game** (Browser, PC, Steam Deck, or Android) | [Quickstart: Play Your First Game](tutorials/quickstart.md) |
| **Package a game** into Windows, macOS, Linux, Android, or Web builds | [Package Your Game (No Tools Needed)](tutorials/package_your_game.md) |
| **Apply translation patches, custom fonts, or SoundFonts** | [Game Patches, Mod Overlays & SoundFonts](guides/game_patches.md) |
| **Fix text, audio, or archive loading issues** | [Troubleshooting & Common Pitfalls](guides/troubleshooting.md) |
| **Build from source or contribute to the engine** | [Building EasyWolf from Source](tutorials/building_from_source.md) |

## What EasyWolf Provides

- **Cross-platform native playback:** Play WOLF RPG games directly on Windows, Linux, Steam Deck, macOS, Android, and modern browsers (via WebAssembly), with hardware GPU acceleration or CPU software fallback.

- **Memory-safe Rust engine:** Built from scratch from independent behavioral specifications, containing zero proprietary code.

- **Direct archive loading and `.sav` saves:** Open games from folders or `.zip`, `.7z`, and `.rar` archives with built-in Japanese font fallback and a bundled MIDI instrument bank (SoundFont). EasyWolf reads and writes the original `.sav` save files.

- **Customizable controls:** Plug-and-play controller support, per-game gamepad remapping, and a live in-game touch layout editor on Android.

## Documentation Map

### Tutorials

- [**Quickstart: Play Your First Game**](tutorials/quickstart.md): Launch a game in your browser, on desktop, or on Android in a few minutes.

- [**Package Your Game (No Tools Needed)**](tutorials/package_your_game.md): Build standalone releases for five platforms using only the EasyWolf desktop app.

- [**Building EasyWolf from Source**](tutorials/building_from_source.md): Set up Rust, platform dependencies, and workspace quality gates.

### How-To Guides

- [**Game Packaging & Asset Compression**](guides/packaging_and_compression.md): Standalone desktop builds, commercial configuration (`easywolf.toml`), Android APKs, and Web PWA bundles.

- [**Game Patches, Mod Overlays & SoundFonts**](guides/game_patches.md): Non-destructive translation overlays, font overrides, and custom `.sf2` SoundFonts.

- [**Contributor & Debugging Workflows**](contributing_workflow.md): Adding VM opcodes, multi-version compatibility gates, fuzzing, and regression audits.

- [**Troubleshooting & Common Pitfalls**](guides/troubleshooting.md): Fixes for missing glyphs, encoding errors, audio quirks, and archive loading issues.

### Technical Reference

- [**Binary Format Specifications**](formats.md): Field-level layouts for `Game.dat`, `DataBase.dat`, `TileSetData.dat`, `MapTree.dat`, `Map*.mps`, and `Save*.sav`.

- [**Kaitai Struct Binary Schemas**](schemas/README.md): Machine-verifiable `.ksy` schemas for WOLF RPG binary formats.

- [**CLI Packaging & Runtime Reference**](reference/cli_tools.md): Flags, environment variables, and exit codes for `wolf-desktop` and repository tools.

- [**Diagnostics HUD & Telemetry**](reference/diagnostics_hud.md): Live performance metrics, picture inspector, and variable debugger tabs.

### Architecture & Deep Dives

- [**Architecture & Subsystems**](architecture.md): Crate boundaries, pipeline data flow, and platform abstraction layers.

- [**Codebase Architecture & Internals**](codebase_internals.md): Crate-by-crate walkthrough of `wolf-parsers`, `wolf-core`, `wolf-render`, `wolf-host`, and `wolf-web`.

- [**Engine Execution Semantics**](engine_semantics.md): Fixed 60 UPS simulation loop, event subroutines, 32-bit math, collision physics, picture compositing, and audio loops.

- [**Empirical Performance Benchmarks**](benchmarks.md): Startup time, memory usage, frame latency, and save parsing throughput compared with native `Game.exe`.

## Online Tools & Portals

- [**Live Web Player**](play/index.html): Drag-and-drop WebAssembly player with offline PWA caching.

- [**API Reference Hub**](api/index.html): Searchable Rustdoc documentation for all workspace crates.

- [**Code Coverage Report**](coverage/index.html): Line-by-line test coverage dashboard built with `cargo-llvm-cov`.
