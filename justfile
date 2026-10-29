# EasyWolf Development Recipes
# Run `just` to see available recipes, or `just check` to run all quality gates.

# Canonical reference game targets (.targets/); the old folder names (wolf_game, wolf_game_v224, wolf_game_v3) are symlinks to them
#   sample -> wolf_game_v3691_en   English v3.691 Sample Game
#   v224   -> wolf_game_v224z_en   English v2.24Z Classic Sample Game
#   v3     -> wolf_game_v3733_ja   Japanese v3.733 Sample Game (the save-state goldens' build)
#   v3735  -> wolf_game_v3735_ja   Japanese v3.735 Sample Game, kept beside v3.733 to diff the two builds
target-sample := ".targets/wolf_game_v3691_en/Data"
target-mf     := ".targets/mad_father/Data"
target-v3     := ".targets/wolf_game_v3733_ja/Data"
target-v3735  := ".targets/wolf_game_v3735_ja/Data"
target-mayo   := ".targets/mayoroba/Data"

# Default game for desktop and web: EASYWOLF_DATA_DIR, else the 2.24Z Sample Game when present
game := env_var_or_default("EASYWOLF_DATA_DIR", if path_exists(target-sample) == "true" { target-sample } else { "" })

# Default recipe lists all available commands
default:
    @just --list

# ==============================================================================
### 1. Quality Gates & Checks
# ==============================================================================

# Run all quality checks: formatting, linting, and tests
check: fmt-check lint test test-tools wasm-check

# Format all workspace code in place
fmt:
    cargo fmt

# Verify code formatting without making changes
fmt-check:
    cargo fmt -- --check

# Run clippy with strict workspace lints (warnings treated as errors)
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Run all workspace unit, integration, and doc tests
test:
    cargo test --workspace

# Run all workspace tests in parallel across all CPU cores with cargo-nextest (fast test runner)
test-fast:
    @if command -v cargo-nextest >/dev/null 2>&1; then \
        cargo nextest run --workspace; \
    else \
        echo "cargo-nextest not found, running standard cargo test (install: cargo install cargo-nextest --locked)"; \
        cargo test --workspace; \
    fi

# Offline tests of the Python golden-capture tooling (frame hook protocol, burst selection, run checks, promotion) and of the parity atlas data generator
test-tools:
    python3 -m unittest tools/test_golden_hook.py tools/test_generate_parity_manifest.py tools/test_range_server.py tools/test_zip_game.py

# Run wolf-parsers test fixtures specifically (v3 and v2.24 synthetic fixtures, no .targets/ needed)
test-fixtures:
    cargo test -p wolf-parsers --test fixtures_test

# Check the platform-agnostic crates and the browser client for wasm32
wasm-check:
    cargo check -p wolf-core -p wolf-host -p wolf-web --target wasm32-unknown-unknown
    cargo clippy -p wolf-host -p wolf-web --target wasm32-unknown-unknown -- -D warnings

# ==============================================================================
### 2. Desktop Runners
# ==============================================================================

# Launch the desktop window (release build) on TARGET (sample, mf, v3, mayoroba, or path; default: Sample Game)
desktop TARGET="":
    cargo run -p wolf-desktop --release -- {{ if TARGET == "" { game } else if TARGET == "mf" { target-mf } else if TARGET == "madfather" { target-mf } else if TARGET == "v3" { target-v3 } else if TARGET == "v3735" { target-v3735 } else if TARGET == "sample3" { target-v3 } else if TARGET == "sample" { target-sample } else if TARGET == "mayoroba" { target-mayo } else if TARGET == "v2" { target-sample } else { TARGET } }}

# Launch the desktop window in dev mode (debug build: faster compile) on TARGET (sample, mf, v3, mayoroba, or path)
desktop-dev TARGET="":
    cargo run -p wolf-desktop -- {{ if TARGET == "" { game } else if TARGET == "mf" { target-mf } else if TARGET == "madfather" { target-mf } else if TARGET == "v3" { target-v3 } else if TARGET == "v3735" { target-v3735 } else if TARGET == "sample3" { target-v3 } else if TARGET == "sample" { target-sample } else if TARGET == "mayoroba" { target-mayo } else if TARGET == "v2" { target-sample } else { TARGET } }}

# --- Release shortcuts (desktop, release build) ---
# Launch Woditor 2.24Z Sample Game (mature 2.x reference)
sample: (desktop "sample")

# Launch a v2.x Wolf game (early 2.x reference)
mf: (desktop "mf")

# Launch Woditor 3.x Sample Game (modern 3.x reference)
v3: (desktop "v3")

# Launch a Wolf game (3.x, UTF-8, SE.wolf archive)
mayoroba: (desktop "mayoroba")

# --- Dev shortcuts (desktop, debug build) ---
# Launch 2.24Z Sample Game in dev mode
dev-sample: (desktop-dev "sample")

# Launch a v2.x Wolf game in dev mode
dev-mf: (desktop-dev "mf")

# Launch Woditor 3.x in dev mode
dev-v3: (desktop-dev "v3")

# Launch a Wolf game in dev mode
dev-mayoroba: (desktop-dev "mayoroba")

# ==============================================================================
### 3. Web & PWA Client
# ==============================================================================

# Build the browser client into crates/wolf-web/pkg, linking TARGET (default: Sample Game) as its game
web TARGET="":
    crates/wolf-web/build.sh {{ if TARGET == "" { game } else if TARGET == "mf" { target-mf } else if TARGET == "madfather" { target-mf } else if TARGET == "v3" { target-v3 } else if TARGET == "v3735" { target-v3735 } else if TARGET == "sample3" { target-v3 } else if TARGET == "sample" { target-sample } else if TARGET == "mayoroba" { target-mayo } else if TARGET == "v2" { target-sample } else { TARGET } }}

# Build the browser client and serve it on http://127.0.0.1:PORT/ (TARGET: sample, mf, v3, mayoroba, or path)
web-serve PORT="8080" TARGET="": (web TARGET)
    @echo "Serving the browser client on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory crates/wolf-web --bind 127.0.0.1 {{PORT}}

# Build the browser client and serve it with no game on http://127.0.0.1:PORT/: drop a game (.zip or folder) on the page to play it
web-drop PORT="8080":
    crates/wolf-web/build.sh
    mkdir -p target/web-drop
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/index.html" target/web-drop/index.html
    for f in sw.js manifest.webmanifest icon-192.png icon-512.png; do ln -sfn "{{justfile_directory()}}/crates/wolf-web/$f" target/web-drop/$f; done
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/pkg" target/web-drop/pkg
    @echo "Serving the drop page on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory target/web-drop --bind 127.0.0.1 {{PORT}}

# Build the browser client and serve TARGET (sample, mf, v3, mayoroba, or path) zipped, to be streamed by byte ranges, on http://127.0.0.1:PORT/ (F1 shows the download progress; MIDI music uses the SoundFont build.sh would link)
web-stream PORT="8080" TARGET="":
    #!/usr/bin/env sh
    set -eu
    data="{{ if TARGET == "" { game } else if TARGET == "mf" { target-mf } else if TARGET == "madfather" { target-mf } else if TARGET == "v3" { target-v3 } else if TARGET == "v3735" { target-v3735 } else if TARGET == "sample3" { target-v3 } else if TARGET == "sample" { target-sample } else if TARGET == "mayoroba" { target-mayo } else if TARGET == "v2" { target-sample } else { TARGET } }}"
    crates/wolf-web/build.sh
    mkdir -p target/web-stream/game
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/index.html" target/web-stream/index.html
    for f in sw.js manifest.webmanifest icon-192.png icon-512.png; do ln -sfn "{{justfile_directory()}}/crates/wolf-web/$f" target/web-stream/$f; done
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/pkg" target/web-stream/pkg
    python3 tools/zip_game.py "$data" target/web-stream/game.zip
    soundfont=$(crates/wolf-web/find_soundfont.sh "$data")
    if [ -n "$soundfont" ]; then
        ln -sfn "$(cd "$(dirname "$soundfont")" && pwd)/$(basename "$soundfont")" target/web-stream/game/soundfont.sf2
        echo "linked $soundfont (MIDI music)"
    else
        rm -f target/web-stream/game/soundfont.sf2
        echo "no SoundFont found; MIDI music is skipped (set EASYWOLF_SOUNDFONT)"
    fi
    echo "Streaming the game on http://127.0.0.1:{{PORT}}/index.html?stream=game.zip (Ctrl+C stops)"
    exec python3 tools/range_server.py --bind 127.0.0.1 --port {{PORT}} --directory target/web-stream

# --- Web shortcuts ---
# Serve 2.24Z Sample Game in browser (default: port 8080)
web-sample PORT="8080": (web-serve PORT "sample")

# Serve a v2.x Wolf game in browser (default: port 8080)
web-mf PORT="8080": (web-serve PORT "mf")

# Serve Woditor 3.x in browser (default: port 8080)
web-v3 PORT="8080": (web-serve PORT "v3")

# Serve a Wolf game in browser (default: port 8080)
web-mayoroba PORT="8080": (web-serve PORT "mayoroba")

# ==============================================================================
### 4. Mobile (Android APK)
# ==============================================================================

# Package a game into a self-contained standalone Android APK (TARGET: sample, mf, v3, mayoroba)
apk TARGET="sample" OUT="dist/android" *EXTRA="":
    python3 tools/package_apk.py --target {{TARGET}} --out-dir {{OUT}} {{EXTRA}}

# ==============================================================================
### 5. Autonomous Auditing & Fuzzing
# ==============================================================================

# Audit the Sample Game: dialogue typography, a headless walkthrough, scene invariants, audio and speech assets (fails on any finding)
audit:
    cargo run -p wolf-host --example inspect_typography -- --audit-game

# Audit a v2.x Wolf game: headless walkthrough, scene invariants, and visual goldens
audit-mad-father:
    cargo run -p wolf-host --example audit_v200

# Run full multi-target audit suite across all reference titles
audit-all: audit audit-mad-father explore-all

# Same as audit (the text report)
audit-text: audit

# Run autonomous explorer bot (TARGET: sample, mf, v3, v3735, mayoroba; MAPS: max maps; TICKS: max ticks; EXTRA: more flags, e.g. --exits-first)
explore TARGET="mf" MAPS="5" TICKS="3000" *EXTRA="":
    cargo run -p wolf-host --example explore_game -- --target {{TARGET}} --max-maps {{MAPS}} --max-ticks {{TICKS}} {{EXTRA}}

# Explore the Japanese v3.735 Sample Game headlessly (3 maps, 1000 ticks)
explore-v3735:
    cargo run -p wolf-host --example explore_game -- --target v3735 --max-maps 3 --max-ticks 1000

# Explore every reference game headlessly (3 maps, 1000 ticks each; fails on any skipped opcode, missing asset or hang)
explore-all:
    cargo run -p wolf-host --example explore_game -- --target sample --max-maps 3 --max-ticks 1000
    cargo run -p wolf-host --example explore_game -- --target mf --max-maps 3 --max-ticks 1000 --prologue skip
    cargo run -p wolf-host --example explore_game -- --target v3 --max-maps 3 --max-ticks 1000
    cargo run -p wolf-host --example explore_game -- --target v3735 --max-maps 3 --max-ticks 1000
    cargo run -p wolf-host --example explore_game -- --target mayoroba --max-maps 3 --max-ticks 1000

# Fuzz a game headlessly with the explorer bot: random walks, random answers and mashed keys (TARGET: sample, mf, v3, v3735, mayoroba; TICKS: max ticks; EXTRA: more flags, e.g. --seed 7 --log-errors)
fuzz TARGET="mf" TICKS="5000" *EXTRA="":
    cargo run -p wolf-host --example explore_game -- --target {{TARGET}} --fuzz --max-ticks {{TICKS}} {{EXTRA}}

# Statically lint a game's event bytecode and assets: opcode coverage, variable/flag/database bounds, asset existence, call targets, branch balance (TARGET: sample, mf, v3, v3735, mayoroba)
audit-static TARGET="mf":
    cargo run -p wolf-host --example audit_game_static -- --target {{TARGET}}

# Load every map of a game headlessly and run it for a few ticks: no panics, missing assets or runaway event loops (TARGET: sample, mf, v3, v3735, mayoroba)
sweep-maps TARGET="mf":
    cargo run -p wolf-host --example sweep_maps -- --target {{TARGET}}

# Fuzz every common event with boundary arguments: no panics, bounded call depth (TARGET: sample, mf, v3, v3735, mayoroba)
fuzz-ce TARGET="mf":
    cargo run -p wolf-host --example fuzz_common_events -- --target {{TARGET}}

# ==============================================================================
### 6. Parity Atlas & Visual Goldens
# ==============================================================================

# Render a full stitched PNG map for visual comparison with Editor.exe (TARGET: sample, mf, v3, mayoroba; MAP: id or name)
render-map TARGET="mf" MAP="3" *EXTRA="":
    cargo run -p wolf-host --example render_map -- --target {{TARGET}} {{MAP}} {{EXTRA}}

# Render every map of a target game to stitched PNGs, and each map's passes as transparent layers for the parity atlas's layer viewer (renders/maps/layers/<map>/; TARGET: sample, mf, v3, mayoroba)
render-all-maps TARGET="mf" *EXTRA="":
    cargo run -p wolf-host --example render_map -- --target {{TARGET}} --all --split {{EXTRA}}
    python3 tools/generate_parity_manifest.py

# Generate the visual parity manifest and update the parity atlas
parity-report:
    python3 tools/generate_parity_manifest.py

# Score the engine's headless replay against the captured gold masters of every reference game: one similarity per checkpoint (pass at 98.0 %, volatile native pixels and glyph rasterisation excepted); exits 0 unless a checkpoint cannot be compared or the oracle fails. EXTRA: --strict (exit 1 on any fail), --against PATH (fail on a drop over 0.5 point), --target, --masks (lists each diff's pixel clusters), --tick-slack N and --native-dir DIR (score a scratch burst folder, renders go to renders/scratch). A checkpoint whose golden has a burst (NAME/burst.json) is scored as the best engine tick (within --tick-slack of the plan tick) against its one fixed native frame, the golden (section 9); it also reports settled_ms and settled_kind (still, cycle or no; a static or text checkpoint is flagged unsettled when no, unless settle_ms = 0), the motion agreement of the last second and the worst 32x32 tile (measurement only); the diff of the scored pair is written for every checkpoint. Skips targets without .targets/ games or goldens. Also refreshes the parity atlas data from the same results
golden-all *EXTRA:
    cargo run -p wolf-host --example golden_compare -- --json .targets/golden_latest.json {{EXTRA}}; status=$?; python3 tools/generate_parity_manifest.py; exit $status

# Score the engine's frames against the native save-state captures of a game and refresh the atlas's Save Catalog: one similarity per captured checkpoint (renders in renders_save/)
golden-saves TARGET *EXTRA="":
    cargo run -p wolf-host --example golden_compare -- --save-goldens {{TARGET}} --json .targets/golden_latest.json {{EXTRA}}; status=$?; python3 tools/generate_parity_manifest.py; exit $status

# Score the engine's replay of the scripts that start from a loaded save (sample_load, v3_load, mayoroba_load, mayoroba_load_z: Game.exe and the engine load <game>/load_seed/Save, goldens in <game>/goldens_load, renders in renders_load): capture each first with `just golden-capture sample sample_load --mute` (or v3 v3_load, mayoroba mayoroba_load, mayoroba mayoroba_load_z, whose goldens_load_z/ and renders_load_z/ are its own); a script without goldens is skipped. Not part of golden-all or the parity atlas. EXTRA: the golden-all options, e.g. --masks, --tick-slack N
golden-load *EXTRA:
    cargo run -p wolf-host --example golden_compare -- --target sample_load --target v3_load --target mayoroba_load --target mayoroba_load_z --json .targets/golden_load_latest.json {{EXTRA}}

# Replay the scripts that start from the engine-written seeds (sample_load_eng, v3_load_eng, mayoroba_load_eng: `just write-seed` made `seeds_engine/`) on the engine side only, no goldens needed: per checkpoint the engine frame's tick, mean level and hash, the frames in renders_load_eng/, and the oracle against the seed. They are scored once the owner has captured them natively. EXTRA: e.g. --goldens DIR to score the frames against another folder's goldens (the unedited native run's goldens_load: the checkpoints that drop are the ones the edits show in)
golden-load-eng *EXTRA:
    cargo run -q -p wolf-host --example golden_compare -- --engine-only --target sample_load_eng --target v3_load_eng --target mayoroba_load_eng {{EXTRA}}

# Replay the scripts that start from the engine-written seeds saved after a map transfer (sample_load_xfer, v3_load_xfer, mayoroba_load_xfer: `just write-seed ... --map ID,X,Y` made `seeds_xfer/`, so the load lands on another map than the source save's) on the engine side only, as golden-load-eng does: per checkpoint the engine frame's tick, mean level and hash, the frames in renders_load_xfer/, and the oracle against the seed. They are scored once the owner has captured them natively. EXTRA as golden-load-eng
golden-load-xfer *EXTRA:
    cargo run -q -p wolf-host --example golden_compare -- --engine-only --target sample_load_xfer --target v3_load_xfer --target mayoroba_load_xfer {{EXTRA}}

# Capture gold masters from the real Windows Game.exe via powershell.exe (WSL2 only; skips elsewhere): a burst of presented frames per checkpoint from an in-process Present hook (needs Windows `py` with frame-hook 17.x; --no-hook = old PrintWindow grab, not valid on Direct3D 11 games). TARGET: sample, mf, v3, mayoroba; SCRIPT: tools/golden_capture/scripts/<name>.toml (default: the target's)
golden-capture TARGET SCRIPT="" *EXTRA="":
    python3 tools/golden_capture.py capture {{TARGET}} {{ if SCRIPT == "" { TARGET } else { SCRIPT } }} {{EXTRA}}

# Capture save-state goldens from Windows Game.exe for a target or single checkpoint: TARGET [CHECKPOINT]. A game's checkpoints share one Game.exe session: the first boots cold, the next ones load their save through an F12 soft reset (a failed reset falls back to a fresh boot). EXTRA: --batch-size N (checkpoints per session, 0 = all, 1 = a cold boot each, the slower reference), --skip-existing, --mute
golden-capture-saves TARGET CHECKPOINT="" *EXTRA="":
    python3 tools/golden_capture.py capture-saves {{TARGET}} {{CHECKPOINT}} {{EXTRA}}

# Crop a Windows Snipping Tool window-mode screenshot to native game resolution
crop-golden SRC DEST="":
    python3 tools/crop_golden.py {{SRC}} {{DEST}}

# ==============================================================================
### 7. Utilities & Maintenance
# ==============================================================================

# Dump or diff the decoded state stream of native saves: FILE [--ints] [--out PATH], or A B --diff
dump-save *ARGS:
    cargo run -q -p wolf-core --example dump_save -- {{ARGS}}

# Write an engine-written seed slot: load the native save SRC as the slot game does, apply the edits (--map ID,X,Y, --hero X,Y, --var N=V, --cdb TYPE,ROW,FIELD=V, --erase-picture ID; --data DIR when SRC is not below .targets/<game>/), save it with the native writer to OUT (a SaveDataNN.sav named as SRC, or a folder) and print the stream fields that differ from SRC; refuses when the writer falls back to the snapshot
write-seed *ARGS:
    cargo run -q -p wolf-host --example write_seed -- {{ARGS}}

# Generate the save-state catalog of a game from its maps, one native save per checkpoint (<Map>_static, <Map>_<Event>_talk1, <Map>_step1) under .targets/<game>/save_goldens/; promoted checkpoints are kept. EXTRA: --data DIR, --out-dir DIR, --types static,talk,step, --max-per-map N, --map ID, --dry-run, --force
generate-save-goldens TARGET="sample" *EXTRA="":
    cargo run -p wolf-host --example generate_save_goldens -- {{TARGET}} {{EXTRA}}

# Per layout, the character and system-block bytes equal in every native stream under .targets, and those that differ (spec E.4): [DIR] [--slots]
save-invariants *ARGS:
    cargo run -q -p wolf-core --example save_invariants -- {{ARGS}}

# Re-extract the synthetic test fixtures from the editor templates in .targets/
update-fixtures:
    python3 tools/extract_fixtures.py

# Configure git to use project hooks (.githooks)
setup-hooks:
    git config core.hooksPath .githooks

# Package a game into a self-contained standalone desktop release (TARGET: sample, mf, v3, mayoroba)
package TARGET="sample" OUT="dist":
    python3 tools/package_game.py --target {{TARGET}} --out-dir {{OUT}}

# Build the desktop executable in debug mode
build:
    cargo build --workspace

# Clean build artifacts
clean:
    cargo clean
