# wolf-tools

> **Headless verification, corpus audit, rendering diagnostics, benchmark, and packaging CLI suite.**

`wolf-tools` separates EasyWolf's 22 offline QA and developer CLI binaries (formerly `crates/wolf-host/examples/`) from the runtime [`wolf-host`](../wolf-host/) crate, keeping runtime builds and inner-loop `wolf-host` tests lean.

---

## CLI Binaries (`src/bin/`)

Run any tool via `cargo run -p wolf-tools --bin <name> -- ...` (or its `just` recipe when available).

### 1. Autonomous Game Audits & Fuzzers
| Binary | `just` Recipe | Purpose |
| :--- | :--- | :--- |
| `audit_game_static` | `just audit-static` | Static bytecode & asset linter (unknown opcodes, missing assets, unbalanced branches). |
| `sweep_maps` | `just sweep-maps` | Spawns the hero on every map of a game headlessly to test autorun/parallel events and tile layers. |
| `explore_game` | `just explore` / `just fuzz` | Autonomous bot explorer and key-mashing fuzzer. |
| `fuzz_common_events` | `just fuzz-ce` | Calls every common event directly with boundary arguments. |
| `audit_corpus` | `just audit-corpus` | Parallel corpus orchestrator: finds the games under a directory at any depth, runs static lint, map sweep and exploration on each, and loads the native saves it finds. |
| `check_eras` | `just test-eras` | Multi-era boot matrix across reference builds and frozen samples. |

### 2. Visual Golden, Differential & Bug Replay
| Binary | Purpose |
| :--- | :--- |
| `golden_compare` | Compares headless rendered frames against native `Game.exe` burst captures. |
| `audit_v200` | End-to-end headless walkthrough and golden audit for the v2.08 reference game. |
| `repeat_check` | Plays a game twice, with and without leaving repeated frames out, and compares every frame (`repeat_check DATA_DIR [--ticks N]`). |
| `replay_state` | Replays a `.ewstate` savestate or `.ewbug.zip` bug bundle headlessly: the last seconds (`--pre`) or from the save it was loaded from (`--from-start`). |
| `run_scenario` | Replays scripted input scenarios and emits `engine.trace.jsonl`. |
| `generate_save_goldens` | Generates native `SaveDataNN.sav` checkpoint catalogs for `golden_compare --save-goldens`. |
| `write_seed` | Edits a native save slot via engine state and writes it back with native serialization. |

### 3. Rendering, Map & Typography Diagnostics
| Binary | `just` Recipe | Purpose |
| :--- | :--- | :--- |
| `inspect_typography` | - | Measures glyph layout, audits dialogue wrapping/codes, and renders calibration cards. |
| `frame_stats` | - | Pixel-level ink, stem-width, bounding-box, and diff diagnostics on PNG frames. |
| `region_diff` | - | Counts differing pixels in a rectangle between two PNGs and emits enlarged diffs. |
| `render_map` | `just render-map` | Composites `.mps` maps into stitched PNGs with optional grid/collision/event overlays. |

### 4. Performance, Memory & Input Probes
| Binary | `just` Recipe | Required Feature | Purpose |
| :--- | :--- | :--- | :--- |
| `bench` | `just bench` | - | Headless frame benchmark (P50/P95/P99/P99.9 per engine phase + parallel picture sweep). |
| `audit_memory` | `just audit-mem` | `mem-stats` | Verifies heap peak and VmHWM against hard ceilings across reference games. |
| `mem_report` | - | `mem-stats` | Prints detailed headless memory breakdown for a game folder or archive. |
| `probe_taps` | - | - | Benchmarks tap-to-navigate cursor probing on Sample Game screens. |

### 5. Build & Packaging Helper
| Binary | Purpose |
| :--- | :--- |
| `game_title` | Prints a game's title from `Game.dat` for `crates/wolf-web/build.sh` and `tools/package_apk.py`. |

## Game Folders and Stand-ins

A game named by a `--target` alias is loaded from its `Data` folder, or from the game folder itself when the game is packed there (`Data.wolf` or `BasicData.wolf`) and `Data/` holds no game data.

The engine replaces what it cannot load with synthetic stand-ins. A tool that plays or renders a game stops with an error naming them instead of reporting on a game it never loaded. `bench` and `run_scenario` accept stand-in graphics, so that fixtures made of data files alone still run, but not stand-in game settings or a stand-in map.

---

## Testing

```bash
# Run unit tests for all wolf-tools libraries and binaries
cargo test -p wolf-tools

# Include memory-budget tool binaries
cargo test -p wolf-tools --features mem-stats
```
