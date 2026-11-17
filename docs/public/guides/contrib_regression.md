# Regression Audits & Visual Golden Comparison

Learn how to audit full games headlessly, stress-test the reference corpus with bot exploration, and compare frames against visual golden baselines to ensure zero behavioral or rendering regressions.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#the-visual-golden-harness">The Visual Golden Harness</a></li>
    <li><a href="#auditing-the-full-game-corpus">Auditing the Full Game Corpus</a></li>
    <li><a href="#single-game-headless-auditing">Single-Game Headless Auditing</a></li>
    <li><a href="#visual-golden-frame-comparison">Visual Golden Frame Comparison</a></li>
    <li><a href="#invariants-checked-during-audit">Invariants Checked During Audit</a></li>
  </ul>
</details>

---

## The Visual Golden Harness

To guarantee bit-accurate and pixel-perfect parity with the original Windows `Game.exe`, EasyWolf features a headless visual regression harness:
- Renders full game scenes, dialogue windows, tilemaps, and picture layers offscreen without opening a desktop window.
- Compares rasterized pixel outputs against reference golden screenshots captured from authentic `Game.exe` executions.
- Validates live VM variable state at designated oracle checkpoints.

---

## Auditing the Full Game Corpus

The primary automated quality gate for game compatibility is the corpus audit runner:

```bash
# Audit every reference game in the default corpus (.targets/woditor_games)
just audit-corpus

# Audit a custom directory or filter by game title
just audit-corpus path/to/games --filter "a v2.x Wolf game"
```

For each game in the corpus, `audit-corpus` executes three headless stages:
1. **Static Audit:** Detects unknown or unhandled opcodes, missing asset files, and out-of-range database records.
2. **Map Sweep:** Loads and ticks every map in the game headlessly (30 ticks each), catching panics, missing tiles, skipped opcodes, and infinite script loops.
3. **Bot Exploration:** Launches an autonomous bot player that navigates map geometry, triggers action buttons, answers dialogue choices, and checks for engine faults.

Exit status `0` indicates complete compliance across all titles. Status `1` flags regressions or unhandled events.

---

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
> You can pass either a game directory containing `Data/`, a packed `.wolf` archive, or a recognized reference target alias (e.g. `sample`, `v200`, `v3`).

---

## Visual Golden Frame Comparison

The `golden_compare` tool replays recorded input sequences against saved frame checkpoints:

```bash
# Run golden comparison against the sample game target
cargo run -p wolf-host --example golden_compare -- --target sample

# Save a baseline results file
cargo run -p wolf-host --example golden_compare -- --target sample --json baseline.json

# Compare subsequent code changes against the baseline
cargo run -p wolf-host --example golden_compare -- --target sample --against baseline.json
```

### Golden Checkpoint Invariants:
- **Pixel Match Threshold:** A frame checkpoint passes when **≥ 98.0%** of evaluated pixels match the reference golden captured from `Game.exe`.
- **Regression Detection:** When running with `--against baseline.json`, any drop in match rate greater than 0.5% fails the build.
- **Oracle Verification:** State oracle checkpoints verify that live variables, party coordinates, and event page switches exactly match expected runtime state.

---

## Invariants Checked During Audit

Every regression audit verifies four critical game invariants:
- **0 Skipped Opcodes:** Every encountered event bytecode command has a fully verified handler.
- **0 Missing Assets:** Every requested picture, tileset, sound, and font is successfully resolved or gracefully substituted.
- **0 Unexpanded Text Codes:** Message escape codes (`@c[n]`, `@s[n]`, `@b`, `\c[n]`, `\v[n]`) are parsed and rendered cleanly.
- **0 Unintended Line Wraps:** Textbox advance metrics conform strictly to official Japanese font wrapping boundaries.
