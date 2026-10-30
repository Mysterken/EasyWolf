# EASYWolf development recipes.
#
#   just                  list the recipes by group
#   just help <recipe>    show a recipe's arguments and full description
#   just check            run every quality gate
#
# Local recipes: a git-ignored `local.just` beside this file is imported when present. An import cannot
# replace a recipe of this file; to override one, write a git-ignored `override.just` that starts with
# `set allow-duplicate-recipes` and `import 'justfile'`, redefine the recipe below that, and run
# `JUST_JUSTFILE=override.just just <recipe>` (or export JUST_JUSTFILE in a git-ignored `.envrc`).

# Reference games in .targets/ (the old names wolf_game, wolf_game_v224 and wolf_game_v3 are symlinks):
#   sample    wolf_game_v3691_en   English v3.691 Sample Game
#   v224      wolf_game_v224z_en   English v2.24Z Classic Sample Game
#   v3        wolf_game_v3733_ja   Japanese v3.733 Sample Game (the save-state goldens' build)
#   v3735     wolf_game_v3735_ja   Japanese v3.735 Sample Game, kept to diff against v3.733
#   v200      v200                 a v2.0x game packed in .wolf archives
#   v300_utf8 v300_utf8            a 3.x game in UTF-8
target-sample := ".targets/wolf_game_v3691_en/Data"
target-v200   := ".targets/v200/Data"
target-v3     := ".targets/wolf_game_v3733_ja/Data"
target-v3735  := ".targets/wolf_game_v3735_ja/Data"
target-utf8   := ".targets/v300_utf8/Data"

# Default game for desktop and web: EASYWOLF_DATA_DIR, else the Sample Game when present.
game := env_var_or_default("EASYWOLF_DATA_DIR", if path_exists(target-sample) == "true" { target-sample } else { "" })

# This justfile, for recipes that call another one.
self := quote(just_executable()) + " --justfile " + quote(justfile())

import? 'local.just'

[private]
default:
    @printf 'EASYWolf recipes. Details: just help <recipe>\n\n'
    @{{self}} --list --unsorted --list-heading ''

# Resolves a reference game alias (sample, sample3, v2, v3, v3735, v200, v300_utf8) to its
# Data folder; anything else is taken as a path, and nothing as the default game.
[private]
_data TARGET="":
    @echo {{ if TARGET == "" { game } else if TARGET == "v200" { target-v200 } else if TARGET == "v3" { target-v3 } else if TARGET == "v3735" { target-v3735 } else if TARGET == "sample3" { target-v3 } else if TARGET == "sample" { target-sample } else if TARGET == "v300_utf8" { target-utf8 } else if TARGET == "v2" { target-sample } else { TARGET } }}

# --- checks -------------------------------------------------------------------------------------

[group('check')]
[doc('Run every quality gate (fmt, clippy, tests, wasm)')]
check: fmt-check lint test test-tools wasm-check

[group('check')]
[doc('Format the workspace in place')]
fmt:
    cargo fmt

[group('check')]
[doc('Check formatting without changing files')]
fmt-check:
    cargo fmt -- --check

[group('check')]
[doc('Clippy on every target, warnings as errors')]
lint:
    cargo clippy --workspace --all-targets -- -D warnings

[group('check')]
[doc('Run the workspace tests')]
test:
    cargo test --workspace

# Uses cargo-nextest when installed (cargo install cargo-nextest --locked), else plain cargo test.
[group('check')]
[doc('Run the workspace tests in parallel (nextest)')]
test-fast:
    @if command -v cargo-nextest >/dev/null 2>&1; then \
        cargo nextest run --workspace; \
    else \
        echo "cargo-nextest not found, running cargo test (install: cargo install cargo-nextest --locked)"; \
        cargo test --workspace; \
    fi

# The parity atlas data generator, the range server and the game zipper.
[group('check')]
[doc('Run the Python tool tests')]
test-tools:
    python3 -m unittest tools/test_generate_parity_manifest.py tools/test_range_server.py tools/test_zip_game.py

# The v3 and v2.24 synthetic fixtures; no .targets/ needed.
[group('check')]
[doc('Run the parser fixture tests')]
test-fixtures:
    cargo test -p wolf-parsers --test fixtures_test

[group('check')]
[doc('Check the core, host and web crates for wasm32')]
wasm-check:
    cargo check -p wolf-core -p wolf-host -p wolf-web --target wasm32-unknown-unknown
    cargo clippy -p wolf-host -p wolf-web --target wasm32-unknown-unknown -- -D warnings

# --- desktop ------------------------------------------------------------------------------------

# TARGET: a reference game (sample, v200, v3, v3735, v300_utf8) or a Data folder; default: the Sample Game.
[group('desktop')]
[doc('Play a game in the desktop window (release build)')]
desktop TARGET="":
    cargo run -p wolf-desktop --release -- $({{self}} _data {{TARGET}})

# TARGET as for `desktop`. Compiles faster, runs slower.
[group('desktop')]
[doc('Play a game in the desktop window (debug build)')]
desktop-dev TARGET="":
    cargo run -p wolf-desktop -- $({{self}} _data {{TARGET}})

[group('desktop')]
[doc('Play the Sample Game')]
sample: (desktop "sample")

[group('desktop')]
[doc('Play the v2.0x game')]
v200: (desktop "v200")

[group('desktop')]
[doc('Play the v3.733 Sample Game')]
v3: (desktop "v3")

[group('desktop')]
[doc('Play the UTF-8 3.x game')]
v300_utf8: (desktop "v300_utf8")

[group('desktop')]
[doc('Play the Sample Game (debug build)')]
dev-sample: (desktop-dev "sample")

[group('desktop')]
[doc('Play the v2.0x game (debug build)')]
dev-v200: (desktop-dev "v200")

[group('desktop')]
[doc('Play the v3.733 Sample Game (debug build)')]
dev-v3: (desktop-dev "v3")

[group('desktop')]
[doc('Play the UTF-8 3.x game (debug build)')]
dev-v300_utf8: (desktop-dev "v300_utf8")

[group('desktop')]
[doc('Build the workspace (debug)')]
build:
    cargo build --workspace

# --- web ----------------------------------------------------------------------------------------

# Builds into crates/wolf-web/pkg and links TARGET (as for `desktop`) as the page's game.
[group('web')]
[doc('Build the browser client with a game')]
web TARGET="":
    crates/wolf-web/build.sh $({{self}} _data {{TARGET}})

# Builds as `web` does, then serves crates/wolf-web on http://127.0.0.1:PORT/ until Ctrl+C.
[group('web')]
[doc('Build and serve the browser client with a game')]
web-serve PORT="8080" TARGET="": (web TARGET)
    @echo "Serving the browser client on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory crates/wolf-web --bind 127.0.0.1 {{PORT}}

# Serves the page with no game on http://127.0.0.1:PORT/: drop a game (.zip or folder) on it to play.
[group('web')]
[doc('Serve the browser client without a game (drop one in)')]
web-drop PORT="8080":
    crates/wolf-web/build.sh
    mkdir -p target/web-drop
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/index.html" target/web-drop/index.html
    for f in sw.js manifest.webmanifest icon-192.png icon-512.png; do ln -sfn "{{justfile_directory()}}/crates/wolf-web/$f" target/web-drop/$f; done
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/pkg" target/web-drop/pkg
    @echo "Serving the drop page on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory target/web-drop --bind 127.0.0.1 {{PORT}}

# Zips TARGET (as for `desktop`) and serves it on http://127.0.0.1:PORT/ to be streamed by byte ranges.
# F1 in the page shows the download progress. MIDI music uses the SoundFont build.sh would link
# (set EASYWOLF_SOUNDFONT to choose one).
[group('web')]
[doc('Serve a game zipped, streamed by byte ranges')]
web-stream PORT="8080" TARGET="":
    #!/usr/bin/env sh
    set -eu
    data="$({{self}} _data {{TARGET}})"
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

[group('web')]
[doc('Serve the Sample Game in the browser')]
web-sample PORT="8080": (web-serve PORT "sample")

[group('web')]
[doc('Serve the v2.0x game in the browser')]
web-v200 PORT="8080": (web-serve PORT "v200")

[group('web')]
[doc('Serve the v3.733 Sample Game in the browser')]
web-v3 PORT="8080": (web-serve PORT "v3")

[group('web')]
[doc('Serve the UTF-8 3.x game in the browser')]
web-v300_utf8 PORT="8080": (web-serve PORT "v300_utf8")

# --- packaging ----------------------------------------------------------------------------------

# TARGET: sample, v200, v3, v300_utf8. EXTRA goes to tools/package_apk.py.
[group('package')]
[doc('Package a game as a standalone Android APK')]
apk TARGET="sample" OUT="dist/android" *EXTRA:
    python3 tools/package_apk.py --target {{TARGET}} --out-dir {{OUT}} {{EXTRA}}

# TARGET: sample, v200, v3, v300_utf8.
[group('package')]
[doc('Package a game as a standalone desktop release')]
package TARGET="sample" OUT="dist":
    python3 tools/package_game.py --target {{TARGET}} --out-dir {{OUT}}

# --- audits -------------------------------------------------------------------------------------

# Dialogue typography, a headless walkthrough, scene invariants, audio and speech assets.
# Fails on any finding.
[group('audit')]
[doc('Audit the Sample Game')]
audit:
    cargo run -p wolf-host --example inspect_typography -- --audit-game

alias audit-text := audit

# Headless walkthrough, scene invariants and visual goldens.
[group('audit')]
[doc('Audit the v2.0x game')]
audit-v200:
    cargo run -p wolf-host --example audit_v200

[group('audit')]
[doc('Run every audit and explore every reference game')]
audit-all: audit audit-v200 explore-all

# Opcode coverage, variable / flag / database bounds, asset existence, call targets, branch balance.
# TARGET: sample, v200, v3, v3735, v300_utf8.
[group('audit')]
[doc("Lint a game's event code and assets statically")]
audit-static TARGET="v200":
    cargo run -p wolf-host --example audit_game_static -- --target {{TARGET}}

# Loads each map and runs it a few ticks: no panics, missing assets or runaway event loops.
# TARGET: sample, v200, v3, v3735, v300_utf8.
[group('audit')]
[doc('Run every map of a game headlessly')]
sweep-maps TARGET="v200":
    cargo run -p wolf-host --example sweep_maps -- --target {{TARGET}}

# TARGET: sample, v200, v3, v3735, v300_utf8. MAPS: most maps to visit. TICKS: most ticks.
# EXTRA: more flags, for example --exits-first.
[group('audit')]
[doc('Explore a game headlessly with the bot')]
explore TARGET="v200" MAPS="5" TICKS="3000" *EXTRA:
    cargo run -p wolf-host --example explore_game -- --target {{TARGET}} --max-maps {{MAPS}} --max-ticks {{TICKS}} {{EXTRA}}

[group('audit')]
[doc('Explore the v3.735 Sample Game (3 maps, 1000 ticks)')]
explore-v3735:
    cargo run -p wolf-host --example explore_game -- --target v3735 --max-maps 3 --max-ticks 1000

# 3 maps and 1000 ticks each; fails on any skipped opcode, missing asset or hang.
[group('audit')]
[doc('Explore every reference game')]
explore-all:
    cargo run -p wolf-host --example explore_game -- --target sample --max-maps 3 --max-ticks 1000
    cargo run -p wolf-host --example explore_game -- --target v200 --max-maps 3 --max-ticks 1000 --prologue skip
    cargo run -p wolf-host --example explore_game -- --target v3 --max-maps 3 --max-ticks 1000
    cargo run -p wolf-host --example explore_game -- --target v3735 --max-maps 3 --max-ticks 1000
    cargo run -p wolf-host --example explore_game -- --target v300_utf8 --max-maps 3 --max-ticks 1000

# Random walks, random answers and mashed keys. TARGET: sample, v200, v3, v3735, v300_utf8.
# TICKS: most ticks. EXTRA: more flags, for example --seed 7 --log-errors.
[group('audit')]
[doc('Fuzz a game headlessly with the bot')]
fuzz TARGET="v200" TICKS="5000" *EXTRA:
    cargo run -p wolf-host --example explore_game -- --target {{TARGET}} --fuzz --max-ticks {{TICKS}} {{EXTRA}}

# No panics and bounded call depth. TARGET: sample, v200, v3, v3735, v300_utf8.
[group('audit')]
[doc('Fuzz every common event with boundary arguments')]
fuzz-ce TARGET="v200":
    cargo run -p wolf-host --example fuzz_common_events -- --target {{TARGET}}

# --- parity -------------------------------------------------------------------------------------

# For comparison with the editor. TARGET: sample, v200, v3, v300_utf8. MAP: an id or a name.
[group('parity')]
[doc('Render one map to a stitched PNG')]
render-map TARGET="v200" MAP="3" *EXTRA:
    cargo run -p wolf-host --example render_map -- --target {{TARGET}} {{MAP}} {{EXTRA}}

# Also writes each map's passes as transparent layers for the atlas's layer viewer
# (renders/maps/layers/<map>/), then refreshes the atlas. TARGET: sample, v200, v3, v300_utf8.
[group('parity')]
[doc('Render every map of a game, with layers')]
render-all-maps TARGET="v200" *EXTRA:
    cargo run -p wolf-host --example render_map -- --target {{TARGET}} --all --split {{EXTRA}}
    python3 tools/generate_parity_manifest.py

[group('parity')]
[doc('Regenerate the parity atlas data')]
parity-report:
    python3 tools/generate_parity_manifest.py

# One similarity per checkpoint, passing at 98.0 % (volatile native pixels and glyph rasterisation
# excepted). Exits 0 unless a checkpoint cannot be compared or the oracle fails. A checkpoint whose
# golden has a burst (NAME/burst.json) is scored as the best engine tick within --tick-slack of the
# plan tick against its one fixed native frame; it also reports settled_ms and settled_kind (still,
# cycle or no; a static or text checkpoint is flagged unsettled when no, unless settle_ms = 0), the
# motion agreement of the last second and the worst 32x32 tile. The diff of the scored pair is written
# for every checkpoint. Skips targets without .targets/ games or goldens, then refreshes the atlas.
# EXTRA: --strict (exit 1 on any fail), --against PATH (fail on a drop over 0.5 point), --target,
# --masks (lists each diff's pixel clusters), --tick-slack N, --native-dir DIR (score a scratch burst
# folder; renders go to renders/scratch).
[group('parity')]
[doc('Score the replay against every gold master')]
golden-all *EXTRA:
    cargo run -p wolf-host --example golden_compare -- --json .targets/golden_latest.json {{EXTRA}}; status=$?; python3 tools/generate_parity_manifest.py; exit $status

# One similarity per captured checkpoint (renders in renders_save/), then refreshes the atlas's Save
# Catalog.
[group('parity')]
[doc("Score a game's save-state goldens")]
golden-saves TARGET *EXTRA:
    cargo run -p wolf-host --example golden_compare -- --save-goldens {{TARGET}} --json .targets/golden_latest.json {{EXTRA}}; status=$?; python3 tools/generate_parity_manifest.py; exit $status

# The scripts sample_load, v3_load, v300_utf8_load and v300_utf8_load_z: Game.exe and the engine load
# <game>/load_seed/Save; goldens in <game>/goldens_load, renders in renders_load (v300_utf8_load_z has
# its own goldens_load_z/ and renders_load_z/). A script without goldens is skipped. Not part of
# golden-all or the parity atlas. EXTRA: the golden-all options, for example --masks, --tick-slack N.
[group('parity')]
[doc('Score the replays that start from a loaded save')]
golden-load *EXTRA:
    cargo run -p wolf-host --example golden_compare -- --target sample_load --target v3_load --target v300_utf8_load --target v300_utf8_load_z --json .targets/golden_load_latest.json {{EXTRA}}

# The scripts sample_load_eng, v3_load_eng and v300_utf8_load_eng, from the seeds `just write-seed`
# made in seeds_engine/; no goldens needed. Per checkpoint: the engine frame's tick, mean level and
# hash, the frames in renders_load_eng/, and the oracle against the seed. EXTRA: for example
# --goldens DIR to score the frames against another folder's goldens.
[group('parity')]
[doc('Replay the engine-written seeds (engine only)')]
golden-load-eng *EXTRA:
    cargo run -q -p wolf-host --example golden_compare -- --engine-only --target sample_load_eng --target v3_load_eng --target v300_utf8_load_eng {{EXTRA}}

# The scripts sample_load_xfer, v3_load_xfer and v300_utf8_load_xfer, from the seeds
# `just write-seed ... --map ID,X,Y` made in seeds_xfer/ (the load lands on another map than the
# source save's). Reports as golden-load-eng does, frames in renders_load_xfer/. EXTRA as
# golden-load-eng.
[group('parity')]
[doc('Replay the seeds saved after a map transfer (engine only)')]
golden-load-xfer *EXTRA:
    cargo run -q -p wolf-host --example golden_compare -- --engine-only --target sample_load_xfer --target v3_load_xfer --target v300_utf8_load_xfer {{EXTRA}}

[group('parity')]
[doc('Crop a window screenshot to the game resolution')]
crop-golden SRC DEST="":
    python3 tools/crop_golden.py {{SRC}} {{DEST}}

# --- saves --------------------------------------------------------------------------------------

# ARGS: FILE [--ints] [--out PATH], or A B --diff.
[group('saves')]
[doc('Show or diff the state stream of native saves')]
show-save *ARGS:
    cargo run -q -p wolf-core --example show_save -- {{ARGS}}

# Loads the native save SRC as the slot game does, applies the edits (--map ID,X,Y, --hero X,Y,
# --var N=V, --cdb TYPE,ROW,FIELD=V, --erase-picture ID; --data DIR when SRC is not below
# .targets/<game>/), saves it with the native writer to OUT (a SaveDataNN.sav named as SRC, or a
# folder) and prints the stream fields that differ from SRC. Refuses when the writer falls back.
[group('saves')]
[doc('Write an edited seed save with the native writer')]
write-seed *ARGS:
    cargo run -q -p wolf-host --example write_seed -- {{ARGS}}

# One native save per checkpoint (<Map>_static, <Map>_<Event>_talk1, <Map>_step1) under
# .targets/<game>/save_goldens/; promoted checkpoints are kept. EXTRA: --data DIR, --out-dir DIR,
# --types static,talk,step, --max-per-map N, --map ID, --dry-run, --force.
[group('saves')]
[doc("Generate a game's save-state catalog")]
generate-save-goldens TARGET="sample" *EXTRA:
    cargo run -p wolf-host --example generate_save_goldens -- {{TARGET}} {{EXTRA}}

# Per layout, the character and system-block bytes that are equal in every native stream under
# .targets, and those that differ. ARGS: [DIR] [--slots].
[group('saves')]
[doc('List the bytes shared by every native save')]
save-invariants *ARGS:
    cargo run -q -p wolf-core --example save_invariants -- {{ARGS}}

# --- maintenance --------------------------------------------------------------------------------

# From the editor templates in .targets/.
[group('maintenance')]
[doc('Rebuild the synthetic test fixtures')]
update-fixtures:
    python3 tools/build_fixtures.py

[group('maintenance')]
[doc('Use the project git hooks (.githooks)')]
setup-hooks:
    git config core.hooksPath .githooks

[group('maintenance')]
[doc('Remove build artifacts')]
clean:
    cargo clean

# --- help ---------------------------------------------------------------------------------------

# Prints the usage, the one-line description and the comment block written above the recipe (in this
# justfile or in local.just). Without a recipe, lists every recipe.
[group('help')]
[doc('Show the full description of a recipe')]
help RECIPE="":
    #!/usr/bin/env sh
    set -eu
    if [ -z "{{RECIPE}}" ]; then exec {{self}}; fi
    {{self}} --usage "{{RECIPE}}" || exit 1
    for file in {{quote(justfile())}} "{{justfile_directory()}}/local.just"; do
        [ -f "$file" ] || continue
        awk -v name="{{RECIPE}}" '
            { sub(/\r$/, ""); line[NR] = $0 }
            END {
                for (i = 1; i <= NR; i++) {
                    if (line[i] !~ ("^" name "([ :*]|$)")) continue
                    first = i
                    while (first > 1 && line[first - 1] ~ /^(#|\[)/) first--
                    print ""
                    for (j = first; j < i; j++) {
                        if (line[j] ~ /^\[doc\(/) {
                            text = line[j]; sub(/^\[doc\(./, "", text); sub(/.\)\]$/, "", text); print "  " text
                        }
                    }
                    shown = 0
                    for (j = first; j < i; j++) {
                        if (line[j] ~ /^#/) {
                            if (!shown) { print ""; shown = 1 }
                            text = line[j]; sub(/^# ?/, "", text); print "  " text
                        }
                    }
                    exit
                }
            }' "$file"
    done
