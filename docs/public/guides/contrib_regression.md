# Regression Audits & Visual Golden Comparison

Audit games headlessly, run automated bot exploration, and compare offscreen rendered frames against reference baselines to catch behavioral or rendering regressions.

## The Visual Golden Harness

To guarantee bit-accurate and pixel-perfect parity with the original Windows `Game.exe`, EasyWolf features a headless visual regression harness:
- Renders full game scenes, dialogue windows, tilemaps, and picture layers offscreen without opening a desktop window.
- Compares rasterized pixel outputs against reference golden screenshots captured from authentic `Game.exe` executions.
- Validates live VM variable state at designated oracle checkpoints.

<div class="interactive-command-builder" id="audit-command-builder">
  <div class="builder-header-row">
    <div class="builder-header">Interactive Audit &amp; Regression Command Generator</div>
    <div class="builder-actions">
      <button type="button" class="builder-action-btn" data-action="reset">Reset</button>
      <button type="button" class="builder-action-btn primary" data-action="copy">Copy</button>
    </div>
  </div>
  <div class="builder-grid">
    <div class="builder-field">
      <label for="aud-task">Audit Tool / Recipe:</label>
      <select id="aud-task">
        <option value="audit-static">just audit-static</option>
        <option value="sweep-maps">just sweep-maps</option>
        <option value="explore">just explore</option>
        <option value="audit-corpus">just audit-corpus</option>
        <option value="test-eras">just test-eras</option>
        <option value="golden">golden_compare</option>
        <option value="typo">inspect_typography</option>
        <option value="bench">just bench</option>
      </select>
    </div>
    <div class="builder-field" data-field="aud-target">
      <label for="aud-target">Game / Corpus Directory:</label>
      <input type="text" id="aud-target" value="path/to/game">
    </div>
    <div class="builder-field" data-field="aud-maps">
      <label for="aud-maps">Max Maps (<code>MAPS</code>):</label>
      <input type="text" id="aud-maps" value="5">
    </div>
    <div class="builder-field" data-field="aud-ticks">
      <label for="aud-ticks">Ticks (<code>TICKS</code>):</label>
      <input type="text" id="aud-ticks" value="3000">
    </div>
    <div class="builder-field" data-field="aud-filter">
      <label for="aud-filter">Title <code>--filter</code> (optional):</label>
      <input type="text" id="aud-filter" value="" placeholder="e.g. Sample Game">
    </div>
    <div class="builder-field" data-field="aud-text">
      <label for="aud-text">Dialogue String:</label>
      <input type="text" id="aud-text" value="The ancient chest unlocks with a heavy click!">
    </div>
    <div class="builder-field" data-field="aud-fontsize">
      <label for="aud-fontsize">Font Size (px):</label>
      <input type="text" id="aud-fontsize" value="12">
    </div>
    <div class="builder-field checkboxes" data-field="aud-exits">
      <label><input type="checkbox" id="aud-exits"> <code>--exits-first</code></label>
    </div>
    <div class="builder-field checkboxes" data-field="aud-1thread">
      <label><input type="checkbox" id="aud-1thread"> <code>RAYON_NUM_THREADS=1</code></label>
    </div>
  </div>
  <div class="builder-output">
    <pre><code class="language-bash hljs">just audit-static path/to/game</code></pre>
  </div>
  <div class="builder-explain"></div>
</div>

## Auditing the Full Game Corpus

The primary automated quality gate for game compatibility is the corpus audit runner:

```bash
# Audit every game folder inside a local directory
just audit-corpus path/to/games

# Filter by game title
just audit-corpus path/to/games --filter "Sample Game"
```

The runner finds games at any depth below the folder (a folder holding `Data/` with game data, `Data.wolf` or `BasicData.wolf` is a game, and the search stops there) and runs up to three games at once (`--jobs N`). For each game it executes three headless stages:
1. **Static Audit:** Detects unknown or unhandled opcodes, missing asset files, and out-of-range database records.
2. **Map Sweep:** Loads and ticks every map in the game headlessly (30 ticks each), catching panics, missing tiles, skipped opcodes, and infinite script loops.
3. **Bot Exploration:** Launches an autonomous bot player that navigates map geometry, triggers action buttons, answers dialogue choices, and checks for engine faults.

A map whose tileset image the game does not ship is skipped and counted (`maps_skipped` in the report) instead of failing the game; pass `--strict-assets` to refuse such a game, which is then reported `incomplete`. A game whose data needs a key or an unlock plugin is reported `locked` and is not counted as a failure. After the games, every native `.sav` file under the folder is loaded and the report counts them per save version; `--freeze-saves DIR` copies one save of each version into `DIR`.

`--json FILE` writes the full report (per game: the status, the static counts, the sweep and exploration counts, the behavior anomalies) and `--markdown FILE` a dashboard.

Exit status `0` indicates complete compliance across all titles. Status `1` flags regressions or unhandled events.

## Single-Game Headless Auditing

When debugging a specific title, you can run each audit stage independently:

```bash
# 1. Statically lint event bytecode and referenced assets
just audit-static path/to/game

# 2. Sweep all maps headlessly for panics or execution faults
just sweep-maps path/to/game

# 3. Let the automated bot player explore maps and choices
just explore path/to/game 5 3000

# 4. Boot-check official Sample Game releases across editor eras (2.02a–3.736)
just test-eras
```

> [!TIP]
> Pass a game folder containing `Data/` or a packed `.wolf` archive directly to `just audit-static`, `just sweep-maps`, and `just explore`.

## Visual Golden Frame Comparison

The `golden_compare` tool replays recorded input sequences against saved frame checkpoints:

```bash
# Run golden comparison against a local game folder with captured goldens
cargo run -p wolf-tools --bin golden_compare -- --data-dir path/to/game

# Save a baseline results file
cargo run -p wolf-tools --bin golden_compare -- --data-dir path/to/game --json baseline.json

# Compare subsequent code changes against the baseline
cargo run -p wolf-tools --bin golden_compare -- --data-dir path/to/game --against baseline.json
```

While the game's keyboard input box is open, a key the script presses goes to the box, as in the desktop player. Enter answers it, Esc cancels it, and Backspace, Left and Right edit it. The game does not see that press. No key types a character: a script holds the game's keys, not the text a keyboard would send with them.

### Scoring a game folder you only have natively captured bursts for

`--game-dir DIR` replays the game in any folder (it is only read) under the target name `game`, with the capture script of `--script FILE`. Pair it with `--native-dir DIR` for the burst folder to score against, `--goldens DIR` for the folder whose `runs/run*` mark the pixels repeat captures disagree on, and `--render-dir DIR` for where the engine frames and diffs are written. `just golden-game` runs the tool with those options:

```bash
just golden-game --game-dir path/to/game --script script.toml --native-dir bursts/run1 --render-dir out --json out.json
```

When the native frames and the engine frames differ in size but have the same aspect ratio (within 1%), for example a window shrunk to fit the monitor, the larger side is resampled with a triangle filter to the smaller size before scoring, and the JSON row carries `native_scale` and `engine_scale`. Frames of another aspect ratio are not compared. `tools/visual_diff.py` passes a resampled frame up to a 4% diff instead of 2%, because the game's own stretch differs from the filter on hard edges.

`tools/visual_diff.py` holds the font- and noise-tolerant block diff and the per-game result card that such comparisons write, and `python3 tools/candidates.py visual SUMMARY.json` turns the cards' summary into ledger cards: `visual_diff` (or `noise` for a checkpoint whose runs disagree), `boot_native_fail` for a game that never presents a frame and `harness_fail` for one that cannot be compared.

### Replaying a recorded random sequence

Random movement and command 121's random operator make a native run differ from a replay. `--rng-tape FILE` feeds the replay the rolls recorded from that run:

```bash
just golden-game --game-dir path/to/game --script script.toml --native-dir bursts/run1 --rng-tape bursts/run1/rng_tape.json
```

- **File:** JSON with `"schema_version": 1`, `initial_seed` (a number or `null`) and `rolls`, whose entries each hold a value `v` and, optionally, `p`, the recorder's present the roll was made at. Other fields are ignored.
- **Rolls made before the recorder attached:** a recorder attaches to a game that already runs. When `hook_ready.json` (`hook_latency_ms`) and `hook_presents.json` (`ms`) beside the tape show that the first recorded roll came later than the attach time, the replay's rolls of that first stretch take nothing from the tape.
- **Loading a save:** when a load restores the generator's saved state, the tape goes on at the entry that follows that state, if the tape holds it.
- **No evidence:** without those files, or when a state does not lead into the tape, the tape is taken in order. The run prints which case applied.
- **Past the last roll:** a generator seeded with `initial_seed` takes over, and each of its draws counts as a fallback.
- **Report:** the run prints the rolls consumed and the fallbacks, and `--json` adds them as `rng_tape`.
- **One target:** a tape records one run, so the flag is refused with more than one target.

Without the flag the replay uses the engine's own generator.

### Replaying recorded clock readings

System variables 28 to 31 (elapsed frames, play time, play time in milliseconds, inner frame rate) follow the clock of the machine a run was recorded on. A game that draws a map from them cannot match without the recorded values. `--clock-tape FILE` hands a replay those values:

```bash
just golden-game --game-dir path/to/game --script script.toml --native-dir bursts/run1 --rng-tape bursts/run1/rng_tape.json --clock-tape bursts/run1/clock_tape.json
```

- **File:** JSON with `"schema_version": 1` and `reads`, in order. Each entry holds the variable `s`, its value `v`, the random rolls `n` made before the read, and the update `c` and present `p` the read was made in.
- **Matching:** the replay's reads take the entries one by one. Each must be of the same variable, come after the same number of rolls (checked with `--rng-tape`), and share an engine tick with the read before it exactly when the two recorded reads share an update.
- **Parting:** at the first read that does not match, the run prints which one and why, and the engine's own clock is read from there on. It never searches for an entry that would fit.
- **Report:** the run prints the readings used.
- **One target:** as with the rolls, the flag is refused with more than one target.

Without the flag nothing changes. A file that lists no read is a recording of a game that never read these variables, so a replay that reads one parts from it.

### Writing the engine state at each checkpoint

A frame diff says that two runs differ, not why. `--state-json FILE` writes what the engine held at each checkpoint's tick, to compare with the same snapshot of a native run:

```bash
just golden-game --game-dir path/to/game --script script.toml --native-dir bursts/run1 --state-json state.json
```

- **Each checkpoint:** the map, the hero's tile, position and facing, up to 256 pictures (lowest IDs first), the running parallel common events, `V[0]` to `V[99]` as a hash and a list of the non-zero ones, and the row count of each variable database type.
- **`null` fields:** what only a native run has, such as its frame counters, and picture sizes.
- **One target:** the file describes one run, so the flag is refused with more than one target.

### Writing the audio calls of a replay

`--audio-json FILE` writes every sound, BGM and BGS play and stop of the replay in call order, to compare with the calls of a native run:

```bash
just golden-game --game-dir path/to/game --script script.toml --native-dir bursts/run1 --audio-json audio.json
```

- **Each event:** its kind, the file, the script tick (0 before the script starts), volume and pitch in percent, pan from -255 to 255, and the channel.
- **Left out:** the steps of level fades.
- **One target:** the flag is refused with more than one target.

### Golden Checkpoint Invariants:
- **Pixel Match Threshold:** A frame checkpoint passes when **≥ 98.0%** of evaluated pixels match the reference golden captured from `Game.exe`.
- **Regression Detection:** When running with `--against baseline.json`, any drop in match rate greater than 0.5% fails the build.
- **Oracle Verification:** State oracle checkpoints verify that live variables, party coordinates, and event page switches match expected runtime state.

## Invariants Checked During Audit

Every regression audit verifies four critical game invariants:
- **0 Skipped Opcodes:** Every encountered event bytecode command has a verified handler.
- **0 Missing Assets:** Every requested picture, tileset, sound, and font is resolved or gracefully substituted.
- **0 Unexpanded Text Codes:** Variable and database interpolation codes (`\v[n]`, `\s[n]`, `\sys[n]`, `\self[n]`, `\cself[n]`, `\udb[...]`, `\cdb[...]`, `\sdb[...]`) are expanded cleanly before rendering.
- **0 Unintended Line Wraps:** Textbox advance metrics conform strictly to official Japanese font wrapping boundaries.
