# Summary

[Introduction](README.md)

# Tutorials

- [Quickstart: Play Your First Game](tutorials/quickstart.md)
  - [Browser & Web Player](tutorials/quickstart_browser.md)
  - [Native Desktop Player](tutorials/quickstart_desktop.md)
  - [Android Player & Handhelds](tutorials/quickstart_android.md)
- [Package Your Game (No Tools Needed)](tutorials/package_your_game.md)
- [Building EasyWolf from Source](tutorials/building_from_source.md)

# How-To Guides

- [Game Packaging & Asset Compression](guides/packaging_and_compression.md)
  - [Commercial Configuration (`easywolf.toml`)](guides/packaging_commercial_config.md)
  - [Standalone Binaries](guides/packaging_desktop.md)
  - [Asset Packaging & Archive Formats](guides/packaging_assets.md)
  - [Web PWA & Android Packages](guides/packaging_mobile_web.md)
- [Game Patches, Mod Overlays & SoundFonts](guides/game_patches.md)
  - [Authoring & Packaging Overlay Mods](guides/patches_overlays.md)
  - [Typography & Font Overrides](guides/patches_fonts.md)
  - [Custom MIDI SoundFonts (.sf2)](guides/patches_soundfonts.md)
- [Contributor & Debugging Workflows](contributing_workflow.md)
  - [Implementing VM Opcodes](guides/contrib_opcodes.md)
  - [Multi-Version Compatibility](guides/contrib_versions.md)
  - [Regression & Golden Audits](guides/contrib_regression.md)
  - [Fuzz Targets & Diagnostics](guides/contrib_fuzzing.md)
  - [Local Container Plugins](guides/contrib_plugins.md)
- [Troubleshooting & Common Pitfalls](guides/troubleshooting.md)
  - [Typography & Font Issues](guides/troubleshooting_typography.md)
  - [Audio & Sound Quirks](guides/troubleshooting_audio.md)
  - [Package & Archive Mounting](guides/troubleshooting_archives.md)

# Technical Reference

- [Technical Reference](formats.md)
  - [Format Overview & Container Architecture](reference/formats_overview.md)
  - [Database Format (DataBase.dat)](reference/formats_database.md)
  - [Map Format (Map*.mps)](reference/formats_maps.md)
  - [Save State Format (Save*.sav)](reference/formats_saves.md)
  - [Execution Trace Schema (*.trace.jsonl)](reference/trace_schema.md)
  - [Kaitai Struct Binary Schemas](schemas/README.md)
  - [CLI Packaging & Runtime Reference](reference/cli_tools.md)
  - [Diagnostics HUD & Telemetry](reference/diagnostics_hud.md)
  - [AI & LLM Documentation](reference/llms.md)

# Architecture & Deep Dives

- [Architecture & Subsystems](architecture.md)
  - [Pipeline Data Flow](explanation/arch_pipeline.md)
  - [Architectural Invariants & Boundaries](explanation/arch_invariants.md)
- [Codebase Architecture & Internals](codebase_internals.md)
  - [wolf-parsers (Binary Formats & Parsers)](explanation/internals_parsers.md)
  - [wolf-core (Event VM & Simulation)](explanation/internals_core.md)
  - [wolf-render (2D Rasterization & Compositing)](explanation/internals_render.md)
  - [wolf-host (Platform Abstraction Layer)](explanation/internals_host.md)
  - [wolf-web (Web Runtime & Clever Streaming)](explanation/internals_web.md)
- [Engine Execution Semantics](engine_semantics.md)
  - [Fixed Simulation Tick (60 UPS Loop)](explanation/semantics_tick.md)
  - [Event Execution Model & Subroutines](explanation/semantics_events.md)
  - [Variable Arithmetic & PRNG](explanation/semantics_variables.md)
  - [Tile Movement & Collision Physics](explanation/semantics_physics.md)
  - [Compositing & Picture Transforms](explanation/semantics_compositing.md)
  - [Audio Loop Tags & MIDI Synthesis](explanation/semantics_audio.md)
- [Empirical Performance Benchmarks](benchmarks.md)
  - [Comparative Benchmark Summary](explanation/bench_summary.md)
  - [Memory Architecture & Cache Budgets](explanation/bench_memory.md)
  - [Save State Pipeline](explanation/bench_saves.md)

# Interactive Tools & Portals

- [Live Web Player](play/index.html)
- [API Reference Hub](api/index.html)
- [Code Coverage Report](coverage/index.html)
