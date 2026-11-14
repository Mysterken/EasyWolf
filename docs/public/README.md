# Introduction to EasyWolf

Welcome to the **EasyWolf Documentation Portal**.

EasyWolf is an independent, clean-room, memory-safe Rust runtime for **WOLF RPG Editor** games (`Game.exe`).

## Core Goals

<div class="feature-grid">
  <div class="feature-card">
    <div class="feature-card-icon">🌐</div>
    <div class="feature-card-title">Native Cross-Platform Execution</div>
    <div class="feature-card-desc">Play classic WOLF RPG titles natively across Windows, Linux, Steam Deck, macOS, Android, and modern Web browsers (via WebAssembly) without Wine, emulators, or platform hacks.</div>
  </div>
  <div class="feature-card">
    <div class="feature-card-icon">🛡️</div>
    <div class="feature-card-title">Strict Clean-Room Architecture</div>
    <div class="feature-card-desc">Engineered in 100% memory-safe Rust based purely on independent behavioral specifications and binary reverse engineering, containing zero proprietary or decompiled runtime code.</div>
  </div>
  <div class="feature-card">
    <div class="feature-card-icon">⚡</div>
    <div class="feature-card-title">High Performance & Efficiency</div>
    <div class="feature-card-desc">Near-instant cold startup, a bounded memory footprint eliminating legacy memory leaks, low input and audio latency, and battery-friendly execution on handheld and mobile devices.</div>
  </div>
  <div class="feature-card">
    <div class="feature-card-icon">🕹️</div>
    <div class="feature-card-title">Zero-Configuration "Pick Up & Play"</div>
    <div class="feature-card-desc">Drop in an uncompressed game folder or ZIP archive and play immediately. Automated Japanese font fallback, bundled General MIDI soundbank, and native controller mappings work out of the box.</div>
  </div>
</div>

## Choose Your Path

Whether you are here to play your favorite game, package a project for distribution, or contribute to engine development, choose your path below:

<div class="adventure-picker">
  <a href="tutorials/quickstart.html" class="adventure-card" style="text-decoration: none;">
    <div class="adventure-icon">🎮</div>
    <div class="adventure-title">I Want to Play Games</div>
    <div class="adventure-desc">Play in your browser or run natively on PC / Steam Deck in 5 minutes.</div>
  </a>
  <a href="guides/packaging_and_compression.html" class="adventure-card" style="text-decoration: none;">
    <div class="adventure-icon">🛠️</div>
    <div class="adventure-title">I'm a Creator or Modder</div>
    <div class="adventure-desc">Package games for distribution, apply translations, and configure custom assets.</div>
  </a>
  <a href="tutorials/building_from_source.html" class="adventure-card" style="text-decoration: none;">
    <div class="adventure-icon">🦀</div>
    <div class="adventure-title">I'm an Engine Contributor</div>
    <div class="adventure-desc">Compile Rust crates, implement VM opcodes, and run golden test suites.</div>
  </a>
</div>

> [!NOTE]
> EasyWolf is an independent clean-room project developed through behavioral analysis and open documentation. It is not affiliated with or endorsed by SmokingWOLF or SilverSecond.

## Explore the Documentation

### Tutorials
- [**Quickstart: Play Your First Game**](tutorials/quickstart.md): Zero to playing a title in web or desktop in under 5 minutes.
- [**Building EasyWolf from Source**](tutorials/building_from_source.md): Complete local development setup, cargo checks, and test runner verification.

### How-To Guides
- [**Game Packaging & Asset Compression**](guides/packaging_and_compression.md): Standalone binaries, Android APKs, and Web PWA bundles.
- [**Game Patches, Mod Overlays & SoundFonts**](guides/game_patches.md): Non-destructive overlay modding, translation patches, and custom MIDI SoundFont integration.
- [**Contributor & Debugging Workflows**](contributing_workflow.md): Step-by-step instructions for adding opcodes and running regression audits.
- [**Troubleshooting & Common Pitfalls**](guides/troubleshooting.md): Solutions for missing fonts, mojibake, audio quirks, and archive errors.

### Technical Reference
- [**Binary Format Specifications**](formats.md): Field-level layouts for `Game.dat`, `DataBase.dat`, `TileSetData.dat`, `MapTree.dat`, `Map*.mps`, and `Save*.sav`.
- [**Kaitai Struct Binary Schemas**](schemas/README.md): Machine-verifiable, language-agnostic `.ksy` schemas.
- [**CLI Packaging Tools Reference**](reference/cli_tools.md): Command-line options and exit codes for repository orchestration utilities.
- [**Rustdoc API Reference**](api/wolf_core/index.html): Full API documentation across all workspace crates.
- [**Code Coverage Report**](coverage/index.html): Interactive line-by-line test coverage dashboard (rebuilt every Monday).

### Architecture & Deep Dives
- [**Architecture & Subsystems**](architecture.md): Overview of crate boundaries, pipeline data flow, and platform abstraction layers.
- [**Codebase Architecture & Internals**](codebase_internals.md): Subsystem mechanics, 60 UPS loop, opcode modules, saturating variable arithmetic, and movement physics.
- [**Engine Execution Semantics**](engine_semantics.md): VM tick cycle, event command execution, half-tile walking physics, picture compositing, and audio loop tags.
- [**Empirical Performance Benchmarks**](benchmarks.md): Systematic memory, startup, frame latency, and save parse metrics comparing EasyWolf to native `Game.exe`.

## Interactive Tools & Online Services

- [**🎮 Live Web Player**](play/index.html): Full-featured drag-and-drop WebAssembly player with offline PWA caching.
- [**🦀 API Reference Hub**](api/index.html): Searchable crate reference and type documentation.
- [**📊 Code Coverage Report**](coverage/index.html): Line-by-line test coverage report generated with `cargo-llvm-cov`.
