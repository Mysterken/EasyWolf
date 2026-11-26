# Fuzz Targets, Diagnostics & Logging

Learn how to harden binary parsers with libFuzzer, trace execution with structured engine logging, and inspect live VM state using the in-game diagnostics HUD.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#binary-format-fuzzing--libfuzzer">Binary Format Fuzzing (libFuzzer)</a></li>
    <li><a href="#game-data--event-fuzzing">Game Data & Event Fuzzing</a></li>
    <li><a href="#structured-engine-logging">Structured Engine Logging</a></li>
    <li><a href="#in-game-diagnostics-hud--hotkeys">In-Game Diagnostics HUD & Hotkeys</a></li>
  </ul>
</details>

---

## Binary Format Fuzzing (libFuzzer)

Because EasyWolf parses untrusted binary files (`.dat`, `.mps`, `.wolf`, `.sav`), all format parsers are continuously fuzzed with LLVM libFuzzer:
- **`fuzz_map`**: Fuzzes map bytecode, autotile layers, and event command argument buffers.
- **`fuzz_save`**: Fuzzes save state deserializers, variable dumps, and picture record stacks.
- **`fuzz_dx_archive`**: Fuzzes game package container headers and entry tables for bounds safety and panic resistance.

### Fast Smoke Testing (Stable Toolchain)
Verify that all fuzz targets compile and execute cleanly on dummy buffers without requiring nightly:

```bash
just fuzz-smoke
```

### Coverage-Guided Fuzzing (Nightly Toolchain)
To run continuous, coverage-guided fuzzing, install `cargo-fuzz`, then use `just fuzz-parsers <target> [seconds]` (default 60 seconds; it also caps the memory of a run at 2 GB, so a parser that allocates without bound is a finding and not an out-of-memory kill):

```bash
# Install cargo-fuzz
cargo install cargo-fuzz --locked

# Run continuous fuzzing on map parsing (with 60-second limit)
just fuzz-parsers fuzz_map 60

# Fuzz the archive container parser
just fuzz-parsers fuzz_dx_archive 60

# Fuzz the save state deserializer
just fuzz-parsers fuzz_save 60
```

Every target starts from **seeds** and a **dictionary**. `just fuzz-parsers` passes them automatically (the seeds as a read-only second corpus, so a run never writes into them):

| Target | Seeds | Dictionary | Effect of a 20-second run |
| :--- | :--- | :--- | :--- |
| `fuzz_map` | `fuzz/seeds/fuzz_map/`: nine small synthetic maps, every layout the parser reads (Shift-JIS and UTF-8, compressed and not, with and without events and the command footer) | the marker bytes of the format | about 1,700 coverage edges instead of 42 |
| `fuzz_save` | `fuzz/seeds/fuzz_save/`: ten synthetic saves, v2 and v3 envelopes (all three checksum salts), a Shift-JIS title, payloads without the delimiter, the bare record | the delimiter, the record and the version markers | 376 edges instead of 211 |
| `fuzz_dx_archive` | `fuzz/seeds/fuzz_dx_archive/`: twelve synthetic archives, v3 and v6 (stored and LZSS) and v8 in every crypt version (stored, LZSS, Huffman) | the container magics | 1,335 edges instead of 367 |

Without them the fuzzer cannot guess a 16-byte map header, a keyed save envelope or a valid archive table, and stays at the first check. The seeds are written by tests from the same byte builders as the parsers' unit tests, so they follow the formats, and contain no game data. A test of each target fails when a seed on disk no longer matches what the builders write; regenerate them after a format change:

```bash
just t wolf-parsers --run-ignored only -E 'test(regenerate_the_fuzz_seeds)'
```

The same three targets run every week in CI (`.github/workflows/weekly.yml`), ten minutes each, from a corpus that is kept between weeks. A crashing input is uploaded as the `fuzz-crash-<target>` artifact of the run: download it and reproduce it with the command in the note below.

> [!NOTE]
> Crashing test cases are automatically written to `fuzz/artifacts/<target>/`. Reproduce and debug a crash using:
> ```bash
> cargo +nightly fuzz run fuzz_map fuzz/artifacts/fuzz_map/<crash_file>
> ```

---

## Game Data & Event Fuzzing

In addition to binary format fuzzing, EasyWolf provides headless stress-testing for game event scripts:

```bash
# Fuzz an entire game headlessly with the exploration bot
just fuzz path/to/game

# Fuzz every common event in the game with boundary argument mutations
just fuzz-ce path/to/game
```

---

## Structured Engine Logging

Control logging verbosity using the `EASYWOLF_LOG` environment variable (or `RUST_LOG`). Log output is written to standard error:

```bash
# Trace Event VM opcode dispatch and variable assignments
EASYWOLF_LOG=vm,var cargo run -p wolf-desktop -- path/to/game

# Trace map transfers and transitions
EASYWOLF_LOG=xfer cargo run -p wolf-desktop -- path/to/game

# Set global log level to debug
EASYWOLF_LOG=debug cargo run -p wolf-desktop -- path/to/game
```

### Supported Directives
- **`vm`**: Traces event command dispatch (`wolf_vm=trace`).
- **`var`**: Traces variable assignments and calculations (`wolf_var=debug`).
- **`xfer`**: Traces map transfers and party coordinates (`wolf_xfer=info`).
- **`error`, `warn`, `info`, `debug`, `trace`**: Standard log levels.

### Platform-Specific Logging
- **Desktop (Windows/Linux/macOS):** Console output in debug builds (`just desktop-dev GAME`).
- **Android:** Directives can be set via `EASYWOLF_LOG`, `RUST_LOG`, or by writing to `/sdcard/EasyWolf/log.txt`. Logs output directly to `logcat` (`crates/wolf-android/src/logger.rs`).
- **Web:** Set logging via URL parameter `?log=vm,var` or through browser `sessionStorage` / `localStorage`.

---

## In-Game Diagnostics HUD & Hotkeys

In debug builds and when Developer Mode is enabled (<kbd>F2</kbd> Settings → System), press the following hotkeys in `wolf-desktop`:

| Key | Tab / Action | Information Displayed |
| :--- | :--- | :--- |
| **<kbd>F1</kbd>, <kbd>F3</kbd>, <kbd>F8</kbd>** | **Engine** | Simulation tick rate (60 UPS), frame pacing, active interpreters, memory usage, and fault counter. |
| **<kbd>F7</kbd>** | **Pictures** | Live 7-layer picture stack in z-order, slot IDs, coordinates, opacity, and blend modes. |
| **<kbd>F9</kbd>** | **Variables** | System and User variable tables (paged via Left/Right arrows). |
| **<kbd>Tab</kbd>** | **Cycle Tabs** | Cycles through Engine → Pictures → Variables → Audio → Events. |
| **<kbd>F2</kbd>** | **Settings Modal** | Interactive in-game settings (resolution, SoundFont, controls). |
| **<kbd>F4</kbd>** | **Window Scale** | Toggles window scale (1x → 2x → 3x → 1x). |
| **<kbd>F5</kbd> / <kbd>`</kbd>** | **Fast-Forward** | Accelerates simulation loop while held (requires Developer Mode). |
| **<kbd>F6</kbd>** | **Debug Pause** | Pauses / resumes the simulation; the title shows `[PAUSED]` (requires Developer Mode). |
| **<kbd>.</kbd>** | **Frame Step** | While paused, runs exactly one tick per press; hold to step on (requires Developer Mode). |
| **<kbd>Shift</kbd>+<kbd>F6</kbd>** | **Quick Save State** | Writes `quicksave.ewstate` beside the logs; the title flashes `[STATE SAVED]` (requires Developer Mode). |
| **<kbd>Shift</kbd>+<kbd>F7</kbd>** | **Quick Load State** | Restores `quicksave.ewstate`; the title flashes `[STATE LOADED]` (requires Developer Mode). |
| **<kbd>F10</kbd>** | **Bug Bundle** | Saves a `.ewbug.zip` (state, 3–6 s pre-state, recent input, screenshot, report) beside the logs and copies its path (requires Developer Mode). Replay it headless with `cargo run -p wolf-host --example replay_state -- <game_dir> <bundle> --pre`. |
| **<kbd>F11</kbd>** | **Fullscreen** | Toggles borderless fullscreen display. |
| **<kbd>F12</kbd>** | **Soft Reset** | Returns instantly to game title screen. |

> [!TIP]
> For a full breakdown of every telemetry metric and HUD field, see the [Diagnostics HUD Reference](../reference/diagnostics_hud.md).
