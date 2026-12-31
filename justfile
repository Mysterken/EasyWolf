# EasyWolf development recipes.
#
#   just                  list the recipes by group
#   just help <recipe>    show a recipe's arguments and full description
#   just check            run every quality gate
#
# Games are not part of the repository: recipes that play or inspect one take the path of the game's
# `Data` folder (GAME), or read EASYWOLF_DATA_DIR when it is left out.
#
# Local recipes: a git-ignored `local.just` beside this file is imported when present. An import cannot
# replace a recipe of this file; to override one, write a git-ignored `override.just` that starts with
# `set allow-duplicate-recipes` and `import 'justfile'`, redefine the recipe below that, and run
# `JUST_JUSTFILE=override.just just <recipe>` (or export JUST_JUSTFILE in a git-ignored `.envrc`).

# The game recipes use when GAME is left out.
game := env_var_or_default("EASYWOLF_DATA_DIR", "")

# WebAssembly SIMD for every wasm32 build and check (`wasm-check`, the web player): the pixel loops
# of wolf-render that vectorize for SSE2 and NEON vectorize for simd128 too. The web player needs
# Chrome 91, Firefox 89 or Safari 16.4 and later. `crates/wolf-web/build.sh` and the workflows set
# the same; `.cargo/` is per machine (git-ignored), so the flag lives here.
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS := env_var_or_default("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS", "-C target-feature=+simd128")

# This justfile, for recipes that call another one.
self := quote(just_executable()) + " --justfile " + quote(justfile())

import? 'local.just'
# Heavy cargo commands wait for a machine-wide slot (tools/cargo-slot.sh), so parallel agents and
# worktrees do not each start 16 rustc processes. EASYWOLF_SLOTS / EASYWOLF_JOBS tune it; set
# EASYWOLF_SLOTS=99 to turn the wait off. A machine keeps its own limits (and the nextest profile and
# thread count) in the git-ignored .config/local.env, which the script reads.
slot := "tools/cargo-slot.sh "
# The recipes below build or run cargo without a slot on Linux and macOS. On native Windows they wait
# for the same machine-wide lock; `slot=` on the command line turns both off. There, a `cargo run`
# recipe holds the lock only while it compiles (bench, tests and nextest keep it until they exit).
winslot := if os_family() == "windows" { slot } else { "" }

[private]
default:
    @printf 'EasyWolf recipes. Details: just help <recipe>\n\n'
    @{{self}} --list --unsorted --list-heading ''

# --- checks -------------------------------------------------------------------------------------

[group('check')]
[doc('Run every quality gate (fmt, clippy, rustdoc, boundaries, docs, extra linters, tests in parallel, wasm)')]
check: fmt-check lint lint-lib doc-check lint-boundaries lint-complexity lint-docs lint-extra test-fast test-tools wasm-check

[group('check')]
[doc('Fast inner loop check (fmt, clippy, boundaries, wasm, no tests)')]
quick: fmt-check lint lint-lib lint-boundaries lint-complexity wasm-check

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
    {{slot}}cargo clippy --workspace --all-targets -- -D warnings

# The library code of wolf-core and wolf-parsers alone. Their lib.rs makes the strict lints (`unwrap`,
# indexing, unchecked arithmetic, `as`, function length) `deny` outside the `test-support` feature,
# and `just lint` cannot see them: a workspace build with `--all-targets` pulls in a dev-dependency
# that turns `test-support` on for the whole build. `--lib` leaves dev-dependencies out, as the
# wasm32 and Android builds of CI do, where such a violation would otherwise first fail.
[group('check')]
[doc('Clippy on the wolf-core and wolf-parsers libraries with their deny lints live')]
lint-lib:
    {{slot}}cargo clippy -p wolf-core -p wolf-parsers --lib -- -D warnings

[group('check')]
[doc('Run the workspace tests')]
test:
    {{slot}}cargo test --workspace
    @python3 tools/samples_notice.py

# RUSTDOCFLAGS makes every rustdoc warning (a broken intra-doc link, an unclosed HTML tag) an error;
# `cargo doc` itself has no -D flag. The same command runs in the `lint` job of ci.yml.
[group('check')]
[doc('Build the API docs with rustdoc warnings as errors')]
doc-check:
    RUSTDOCFLAGS="-D warnings" {{slot}}cargo doc --workspace --no-deps

# Needs cargo-machete (cargo install cargo-machete --locked). A false positive is silenced in the
# crate's Cargo.toml with `[package.metadata.cargo-machete] ignored = [...]`, with the reason.
[group('check')]
[doc('Find unused dependencies in the workspace crates (cargo-machete)')]
machete:
    cargo machete

# Rules the type system cannot enforce: frontends hold no gameplay logic, and public source
# comments stay clean-room without internal references or native binary internals.
[group('check')]
[doc('Check architectural boundaries and clean-room comment hygiene')]
lint-boundaries:
    python3 tools/lint_boundaries.py

# The gates clippy lacks, on the production code of every crate (test code left out): a source
# file holds at most 1,200 production lines, a function a Sonar cognitive and a McCabe cyclomatic
# complexity of at most 25. A flat one-arm-per-case table opts out with
# `// lint-complexity: allow(reason = "...")`; `--top N` lists the most complex functions.
[group('check')]
[doc('Check the file sizes and the function complexity of the Rust sources')]
lint-complexity:
    python3 tools/lint_complexity.py

# Public documentation hygiene: clean-room boundaries, HR/Mermaid rules,
# no decorative heading emojis, and no broken relative links across docs/public/,
# root README/CONTRIBUTING, and crate READMEs. Use `--report` for a full inventory.
[group('check')]
[doc('Check public documentation hygiene and relative links')]
lint-docs *ARGS:
    python3 tools/lint_public_docs.py {{ARGS}}

# Needs cargo-deny (cargo install cargo-deny --locked). Policy: deny.toml.
[group('check')]
[doc('Check dependency licenses, advisories, bans and sources (cargo-deny)')]
deny:
    cargo deny check

# Also the places that state the Rust version (tools/lint_toolchain.py).
# The linters of what clippy does not read: the Python tools (ruff.toml), the spelling of sources
# and docs (.typos.toml), the shell scripts and hooks (shellcheck), the workflows (actionlint, and
# zizmor for their security: unpinned actions, broad permissions). They run through uvx, so the only
# prerequisite is uv (https://docs.astral.sh/uv/); the versions are pinned here and ci.yml calls this
# recipe, so the local and CI results are the same.
[group('check')]
[doc('Lint the Python tools, spelling, shell scripts and workflows (ruff, typos, shellcheck, actionlint, zizmor)')]
lint-extra:
    python3 tools/lint_toolchain.py
    python3 tools/lint_exec_bits.py
    uvx ruff@0.17.5 check .
    uvx typos@1.52.2 --format brief
    uvx --from shellcheck-py==0.11.0.1 shellcheck -S warning tools/*.sh .githooks/pre-commit .githooks/pre-push .githooks/commit-msg
    uvx --with shellcheck-py==0.11.0.1 --from actionlint-py==1.7.12.25 actionlint
    uvx zizmor@1.32.0 --no-progress --min-severity medium --config .github/zizmor.yml .github

# A report: it counts the warnings of the stricter lints (`unwrap`/`expect`, indexing, unchecked
# arithmetic, `as` casts, complexity) and of the platform calls wolf-core and wolf-parsers must not
# make (.config/clippy-strict/clippy.toml) in the library code of the two crates, per lint, then
# the complexity lints (cognitive complexity, function length, nesting, large values passed or
# put on the stack; thresholds in clippy.toml) in the library and binary code of the other
# crates. The lints are `deny` in each crate's lib.rs / main.rs (outside tests and, for the two
# core crates, the test-support fixtures), so `just lint-lib` (for the two core crates) and `just lint`
# (for the others) refuse a new violation; a site that is sound by construction carries `#[allow(clippy::lint, reason = "...")]`.
# wolf-ui is generated Slint code and stays outside. This report must stay at 0.
[group('check')]
[doc('Count the warnings of the stricter clippy lints, and of the complexity lints in every crate (a report)')]
lint-strict:
    #!/usr/bin/env bash
    set -euo pipefail
    complexity="-W clippy::cognitive_complexity -W clippy::too_many_lines -W clippy::excessive_nesting -W clippy::large_types_passed_by_value -W clippy::large_stack_arrays"
    {
        CLIPPY_CONF_DIR=.config/clippy-strict {{slot}}cargo clippy -p wolf-core -p wolf-parsers --lib \
            --message-format json -- \
            -W clippy::unwrap_used -W clippy::expect_used -W clippy::indexing_slicing \
            -W clippy::arithmetic_side_effects -W clippy::as_conversions \
            -W clippy::dbg_macro -W clippy::todo -W clippy::unimplemented \
            -W clippy::print_stdout -W clippy::print_stderr \
            $complexity
        {{slot}}cargo clippy -p wolf-render -p wolf-video -p wolf-host -p wolf-host-ui -p wolf-native -p wolf-desktop -p wolf-web -p wolf-packer \
            -p wolf-android --lib --bins --message-format json -- $complexity
    } | python3 tools/clippy_strict_report.py

# Needs gitleaks (https://github.com/gitleaks/gitleaks, `go install` or a release binary). The same
# scan runs on the whole history in security.yml, and on the staged files in the pre-commit hook.
[group('check')]
[doc('Scan the git history for committed secrets (gitleaks)')]
secrets:
    @if command -v gitleaks >/dev/null 2>&1; then \
        gitleaks git --redact --verbose; \
    else \
        echo "gitleaks not found. Install: https://github.com/gitleaks/gitleaks#installing"; \
    fi

# The inner loop of an agent or a person: tests of one crate, optionally one test file or a name
# filter. A file of tests/it is the module of that name. Examples:
#                    just t wolf-core -E 'test(opcode_variables::)'
#                    just t wolf-host -E 'test(tap_walk)'
#                    just t wolf-parsers
[group('check')]
[doc("Run the tests of one crate (extra args go to nextest: -E 'test(FILE::)', -E FILTER)")]
[positional-arguments]
t CRATE *ARGS:
    crate="$1"; shift; {{slot}}cargo nextest run -p "$crate" "$@"

# Maps `git diff` (uncommitted + since master) to crates and their reverse dependencies, and runs
# only those. A change in wolf-core also runs wolf-render, wolf-host and the frontends.
[group('check')]
[doc('Run only the tests the current change can affect')]
[positional-arguments]
test-changed *ARGS:
    {{slot}}python3 tools/test_changed.py "$@"

# Tier 1 of the test pyramid: the whole workspace with no game data (EASYWOLF_FIXTURES=/nonexistent).
# A skip is allowed only for a test that reads an official sample game (Tier 2); an engine-invariant
# test that skips because it found no data fails here.
[group('check')]
[doc('Run the workspace tests with no game data and fail on any non-sample skip')]
[positional-arguments]
test-tier1 *ARGS:
    tools/test_tier1.sh "$@"

# Tier 2 of the test pyramid: the official sample games (WOLF RPG Editor 3.736 Japanese, the
# 3.691 English translation and 2.24 Japanese), downloaded once from their pinned release URLs, checked against their
# SHA-256 and frozen read-only into .targets/fixtures/{sample_ja,sample_en,sample_v224}. Nothing else downloads
# them: `cargo test` and `cargo build` never do. EXTRA: --ja-only, --en-only, --v224-only,
# --ja-zip PATH, --en-zip PATH, --v224-zip PATH (a copy fetched by hand), --force, --verify.
[group('check')]
[doc('Download and freeze the official sample games the Tier 2 tests read')]
setup-samples *EXTRA:
    python3 tools/setup_samples.py {{EXTRA}}

# The tests that need a sample game (.targets/fixtures/) return early and count as passed when it is
# missing. This runs the workspace on a machine that has both samples and fails on every skipped test
# that tools/samples_allowed_skips.txt does not allow (it is what .github/workflows/samples.yml runs).
[group('check')]
[doc('Run the workspace tests with the official sample games and fail on any skipped test')]
[positional-arguments]
test-samples *ARGS:
    tools/test_samples.sh "$@"
# Uses cargo-nextest when installed (cargo install cargo-nextest --locked), else plain cargo test.
# Examples are checked by `just lint` (`cargo clippy --all-targets`) rather than built & linked here.
[group('check')]
[doc('Run the workspace tests in parallel (nextest)')]
test-fast:
    @if command -v cargo-nextest >/dev/null 2>&1; then \
        {{slot}}cargo nextest run --workspace --lib --tests; \
    else \
        echo "cargo-nextest not found, running cargo test (install: cargo install cargo-nextest --locked)"; \
        {{slot}}cargo test --workspace --lib --tests; \
    fi
    @python3 tools/samples_notice.py

# The parity atlas data generator, the range server and the game zipper.
[group('check')]
[doc('Run the Python tool tests in parallel')]
test-tools:
    python3 tools/run_tool_tests.py

# The v3 and v2.24 fixtures tools/build_fixtures.py writes; no game needed.
[group('check')]
[doc('Run the parser fixture tests')]
test-fixtures:
    {{slot}}cargo test -p wolf-parsers --test it fixtures_test::

[group('check')]
[doc('Check the core, host, host-ui and web crates for wasm32')]
wasm-check:
    {{slot}}cargo check -p wolf-core -p wolf-video -p wolf-host -p wolf-host-ui -p wolf-web --target wasm32-unknown-unknown
    {{slot}}cargo clippy -p wolf-core -p wolf-video -p wolf-host -p wolf-host-ui -p wolf-web --target wasm32-unknown-unknown -- -D warnings

# CI's android-check job: clippy for aarch64 Android, then wolf-android's tests. Needs an NDK under
# ANDROID_HOME; the pre-push hook runs it when the pushed commits can change what it sees.
[group('check')]
[doc('Run the CI Android check (needs the Android NDK)')]
android-check:
    {{slot}}python3 tools/android_check.py

# --- desktop ------------------------------------------------------------------------------------

# GAME: the game's Data folder (default: EASYWOLF_DATA_DIR). Without one, the window opens the
# blank test project.
[group('desktop')]
[doc('Play a game in the desktop window (release build)')]
desktop GAME=game *EXTRA:
    cargo run -p wolf-desktop --release -- {{ if GAME == "" { "" } else { quote(GAME) } }} {{ EXTRA }}

# GAME as for `desktop`. Compiles faster, runs slower.
[group('desktop')]
[doc('Play a game in the desktop window (debug build)')]
desktop-dev GAME=game *EXTRA:
    cargo run -p wolf-desktop -- {{ if GAME == "" { "" } else { quote(GAME) } }} {{ EXTRA }}

[group('desktop')]
[doc('Build the workspace (debug)')]
build:
    {{winslot}}cargo build --workspace

# --- web ----------------------------------------------------------------------------------------

# Builds into crates/wolf-web/pkg and links GAME (a Data folder, default: EASYWOLF_DATA_DIR) as the
# page's game.
[group('web')]
[doc('Build the browser client with a game')]
web GAME=game:
    crates/wolf-web/build.sh {{ if GAME == "" { "" } else { quote(GAME) } }}

# Builds as `web` does, then serves crates/wolf-web on http://127.0.0.1:PORT/ until Ctrl+C.
[group('web')]
[doc('Build and serve the browser client with a game')]
web-serve PORT="8080" GAME=game: (web GAME)
    @echo "Serving the browser client on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory crates/wolf-web --bind 127.0.0.1 {{PORT}}

# Serves the page with no game on http://127.0.0.1:PORT/: drop a game (.zip or folder) on it to play.
[group('web')]
[doc('Serve the browser client without a game (drop one in)')]
web-drop PORT="8080":
    crates/wolf-web/build.sh
    mkdir -p target/web-drop/game
    echo "[]" > target/web-drop/game/manifest.json
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/assets/soundfont.sf2" target/web-drop/game/soundfont.sf2
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/index.html" target/web-drop/index.html
    for f in sw.js manifest.webmanifest icon-192.png icon-512.png; do ln -sfn "{{justfile_directory()}}/crates/wolf-web/$f" target/web-drop/$f; done
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/icon-192.png" target/web-drop/favicon.ico
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/pkg" target/web-drop/pkg
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/assets" target/web-drop/assets
    @echo "Serving the drop page on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory target/web-drop --bind 127.0.0.1 {{PORT}}

alias drop := web-drop

# Zips GAME (a Data folder, default: EASYWOLF_DATA_DIR) and serves it on http://127.0.0.1:PORT/ to
# be streamed by byte ranges. F1 in the page shows the download progress. MIDI music uses the
# SoundFont build.sh would link (set EASYWOLF_SOUNDFONT to choose one).
[group('web')]
[doc('Serve a game zipped, streamed by byte ranges')]
web-stream PORT="8080" GAME=game:
    #!/usr/bin/env sh
    set -eu
    data={{ quote(GAME) }}
    if [ -z "$data" ]; then echo "give the game's Data folder: just web-stream PORT GAME" >&2; exit 1; fi
    crates/wolf-web/build.sh
    mkdir -p target/web-stream/game
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/index.html" target/web-stream/index.html
    for f in sw.js manifest.webmanifest icon-192.png icon-512.png; do ln -sfn "{{justfile_directory()}}/crates/wolf-web/$f" target/web-stream/$f; done
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/pkg" target/web-stream/pkg
    ln -sfn "{{justfile_directory()}}/crates/wolf-web/assets" target/web-stream/assets
    python3 tools/zip_game.py "$data" target/web-stream/game.zip
    soundfont=$(sh crates/wolf-web/find_soundfont.sh "$data")
    if [ -n "$soundfont" ]; then
        ln -sfn "$(cd "$(dirname "$soundfont")" && pwd)/$(basename "$soundfont")" target/web-stream/game/soundfont.sf2
        echo "linked $soundfont (MIDI music)"
    else
        rm -f target/web-stream/game/soundfont.sf2
        echo "no SoundFont found; MIDI music is skipped (set EASYWOLF_SOUNDFONT)"
    fi
    echo "Streaming the game on http://127.0.0.1:{{PORT}}/index.html?stream=game.zip (Ctrl+C stops)"
    exec python3 tools/range_server.py --bind 127.0.0.1 --port {{PORT}} --directory target/web-stream

# Loads the built player in a headless Chrome and checks its copying, repainting and fetching.
[group('web')]
[doc('Check the built browser client in a headless browser')]
web-check:
    crates/wolf-web/build.sh
    node tools/web_check.mjs

# --- packaging ----------------------------------------------------------------------------------

# GAME: the game's Data folder (default: EASYWOLF_DATA_DIR); the APK is named after the folder
# above it, and takes the game's title, icon and a package id of its own. EXTRA goes to
# tools/package_apk.py (--dev, --soundfont FILE, --no-smoke). The blank app, with no game, is
# `python3 tools/package_apk.py --blank`.
[group('package')]
[doc('Package a game as a standalone Android APK (COMPRESS: none, lossless, balanced, lossy)')]
apk GAME=game OUT="dist/android" COMPRESS="none" *EXTRA:
    python3 tools/package_apk.py --data {{quote(GAME)}} --out-dir {{OUT}} --compress {{quote(COMPRESS)}} {{EXTRA}}

# The engine app's storage flavour: All files access on top of the default build's VIBRATE, named
# "EasyWolf" with the id com.easywolf.engine; the default (restricted) build is com.easywolf.engine.restricted,
# so the two install side by side. The APK is OUT/easywolf.apk. A packaged game cannot be a storage build.
[group('package')]
[doc('Package the engine app with All files access (easywolf.apk)')]
apk-storage OUT="dist/android" *EXTRA:
    python3 tools/package_apk.py --blank --storage --out-dir {{OUT}} {{EXTRA}}

# GAME: the game's Data folder (default: EASYWOLF_DATA_DIR); the release is named after the
# folder above it.
[group('package')]
[doc('Package a game as a standalone desktop release')]
package GAME=game OUT="dist":
    python3 tools/package_game.py --data {{quote(GAME)}} --out-dir {{OUT}}

# Cross-builds from WSL: rust-lld links (no Windows machine needed), and the MSVC libraries and the
# Windows SDK are read from the Windows drive (/mnt/c, where Visual Studio put them). The folder
# holds wolf-desktop.exe, a SoundFont, a README and one play-*.bat per switch combination (the
# pacing switches: --present-mode, --frame-latency, --tick-source, --timer, ...), each logging to
# logs\. No game is bundled. OUT: where dist/windows goes. EXTRA: --check runs clippy for the
# Windows target instead, --target-dir DIR keeps the build elsewhere than target/windows.
[group('package')]
[doc('Cross-build the Windows pacing test package (dist/windows)')]
package-windows OUT="dist/windows" *EXTRA:
    python3 tools/build_windows.py --out-dir {{OUT}} {{EXTRA}}

# Builds wolf-desktop for Windows (see package-windows for what the cross-build needs), links the
# game's own icon into it and lays out the release the way the game was distributed: Game.exe,
# Game.ini, Data (or the .wolf archives) and the readme files, in OUT/<game title>. No scripts,
# no logs. GAME: the game's folder, or its Data folder (default: EASYWOLF_DATA_DIR).
# PLATFORM linux (a standalone folder: Game, Game.ini, Data, icon.png, a .desktop entry) and macos
# (a <title>.app bundle) build wolf-desktop natively, so run them on that system.
[group('package')]
[doc('Package an authentic desktop game release (PLATFORM: windows, linux or macos; COMPRESS: none, lossless, balanced, lossy)')]
package-desktop GAME=game OUT="dist/desktop" PLATFORM="windows" COMPRESS="none":
    python3 tools/package_desktop.py --platform {{quote(PLATFORM)}} --game {{ if GAME == "" { quote(game) } else { quote(GAME) } }} --out-dir {{quote(OUT)}} --compress {{quote(COMPRESS)}}

[group('package')]
[doc('Package a standalone Linux game folder (build on Linux; COMPRESS: none, lossless, balanced, lossy)')]
package-desktop-linux GAME=game OUT="dist/desktop" COMPRESS="none":
    python3 tools/package_desktop.py --platform linux --game {{ if GAME == "" { quote(game) } else { quote(GAME) } }} --out-dir {{quote(OUT)}} --compress {{quote(COMPRESS)}}

[group('package')]
[doc('Package a macOS .app bundle (build on a Mac; COMPRESS: none, lossless, balanced, lossy)')]
package-desktop-macos GAME=game OUT="dist/desktop" COMPRESS="none":
    python3 tools/package_desktop.py --platform macos --game {{ if GAME == "" { quote(game) } else { quote(GAME) } }} --out-dir {{quote(OUT)}} --compress {{quote(COMPRESS)}}

# --- audits -------------------------------------------------------------------------------------

# GAME: the game's Data folder (default: EASYWOLF_DATA_DIR). Opcode coverage, variable / flag /
# database bounds, asset existence, call targets, branch balance.
[group('audit')]
[doc("Lint a game's event code and assets statically")]
audit-static GAME=game:
    {{winslot}}cargo run -p wolf-tools --bin audit_game_static -- {{ if GAME == "" { "" } else if path_exists(GAME) == "true" { "--data-dir " + quote(GAME) } else { "--target " + quote(GAME) } }}

# GAME as for `audit-static`. Loads each map and runs it a few ticks: no panics, missing assets or
# runaway event loops.
[group('audit')]
[doc('Run every map of a game headlessly')]
sweep-maps GAME=game:
    {{winslot}}cargo run -p wolf-tools --bin sweep_maps -- {{ if GAME == "" { "" } else if path_exists(GAME) == "true" { "--data-dir " + quote(GAME) } else { "--target " + quote(GAME) } }}

# GAME as for `audit-static`. MAPS: most maps to visit. TICKS: most ticks. EXTRA: more flags, for
# example --exits-first.
[group('audit')]
[doc('Explore a game headlessly with the bot')]
explore GAME=game MAPS="5" TICKS="3000" *EXTRA:
    {{winslot}}cargo run -p wolf-tools --bin explore_game -- {{ if GAME == "" { "" } else if path_exists(GAME) == "true" { "--data-dir " + quote(GAME) } else { "--target " + quote(GAME) } }} --max-maps {{MAPS}} --max-ticks {{TICKS}} {{EXTRA}}

# GAME as for `audit-static`. Random walks, random answers and mashed keys. TICKS: most ticks.
# EXTRA: more flags, for example --seed 7 --log-errors.
[group('audit')]
[doc('Fuzz a game headlessly with the bot')]
fuzz GAME=game TICKS="5000" *EXTRA:
    {{winslot}}cargo run -p wolf-tools --bin explore_game -- {{ if GAME == "" { "" } else if path_exists(GAME) == "true" { "--data-dir " + quote(GAME) } else { "--target " + quote(GAME) } }} --fuzz --max-ticks {{TICKS}} {{EXTRA}}

# GAME as for `audit-static`. No panics and bounded call depth.
[group('audit')]
[doc('Fuzz every common event with boundary arguments')]
fuzz-ce GAME=game:
    {{winslot}}cargo run -p wolf-tools --bin fuzz_common_events -- {{ if GAME == "" { "" } else if path_exists(GAME) == "true" { "--data-dir " + quote(GAME) } else { "--target " + quote(GAME) } }}

# GAME as for `audit-static`. MAP: an id or a name. For comparison with the editor's own view.
[group('audit')]
[doc('Render one map to a stitched PNG')]
render-map GAME=game MAP="3" *EXTRA:
    {{winslot}}cargo run -p wolf-tools --bin render_map -- {{ if GAME == "" { "" } else if path_exists(GAME) == "true" { "--data-dir " + quote(GAME) } else { "--target " + quote(GAME) } }} {{MAP}} {{EXTRA}}

# Replays a game folder headlessly with a capture script and scores it against a folder of native bursts.
# ARGS: golden_compare options, for example --game-dir DIR --script FILE --native-dir DIR --goldens DIR
# --render-dir DIR --json FILE. The game folder is only read.
[group('parity')]
[doc('Replay one game folder and score it against native bursts (golden_compare options)')]
golden-game *ARGS:
    {{winslot}}cargo run -q -p wolf-tools --bin golden_compare -- {{ARGS}}

# Runs static lint, map sweep and fast bot exploration across every game in a local games
# directory (`DIR`), several games at a time, and prints one table. Exits 1 when a game
# panics, skips an opcode or meets an engine fault. EXTRA: --filter NAME, --json FILE,
# --markdown FILE, --explore-ticks N, --sweep-ticks N, --jobs N, --strict-static.
[group('audit')]
[doc('Stress-test the entire game corpus in parallel')]
audit-corpus DIR=".targets/woditor_games" *EXTRA:
    {{winslot}}cargo run -p wolf-tools --profile audit --bin audit_corpus -- --dir {{quote(DIR)}} {{EXTRA}}

# Boots reference editor builds and Sample Games when present locally, 120 ticks each, and
# checks they load, keep era invariants and skip no opcode; absent folders are skipped.
[group('audit')]
[doc('Multi-era boot matrix over local reference builds')]
test-eras:
    {{winslot}}cargo run -p wolf-tools --bin check_eras

# Plays a game without a window (GAME, default EASYWOLF_DATA_DIR, else the blank project), a render
# after every tick, and prints the P50/P95/P99/P99.9 latencies of each frame phase the engine
# measures (VM, scene prep, render, UI) and of the whole frame, then reads and decodes every picture
# at once on the worker threads. RAYON_NUM_THREADS=1 gives the single-thread figure. EXTRA:
# --warmup N, --press-every N (press confirm one tick in N).
[group('audit')]
[doc('Headless frame benchmark: P50/P95/P99/P99.9 per phase and a parallel picture sweep')]
bench GAME=game TICKS="600" *EXTRA:
    {{slot}}cargo run -p wolf-tools --release --bin bench -- "{{GAME}}" --ticks {{TICKS}} {{EXTRA}}

# Plays 300 ticks (title, menu, first map) of each configured reference game in its own process
# and checks heap peak and VmHWM against hard ceilings; absent games are skipped.
# Exits 1 when one is over. `mem_report` shows where a game's bytes go.
[group('audit')]
[doc("Verify engine memory usage against hard ceiling budgets")]
audit-mem:
    {{winslot}}cargo run -p wolf-tools --profile audit --features mem-stats --bin audit_memory

# Needs nightly and cargo-fuzz only for a real run (cargo install cargo-fuzz --locked, then
# `cargo +nightly fuzz run fuzz_map`, from the repository root). The smoke test needs neither: it
# builds the fuzz crate with stable and runs each libFuzzer binary once on a dummy buffer, which
# proves the targets compile, link and survive an input. Targets: fuzz/fuzz_targets.
[group('audit')]
[doc('Build the libFuzzer targets and run each once on a dummy input')]
fuzz-smoke:
    #!/usr/bin/env sh
    set -eu
    cargo build --manifest-path fuzz/Cargo.toml --bins
    dummy=$(mktemp)
    trap 'rm -f "$dummy"' EXIT
    head -c 512 /dev/zero > "$dummy"
    for target in fuzz_map fuzz_save fuzz_dx_archive fuzz_savestate; do
        echo "fuzz-smoke: $target"
        "fuzz/target/debug/$target" -runs=1 "$dummy" >/dev/null
    done
    echo "fuzz-smoke: ok"

# A real, coverage-guided run of one libFuzzer target for SECONDS (the weekly workflow runs each
# for ten minutes). Needs a nightly toolchain and cargo-fuzz (cargo install cargo-fuzz --locked).
# The corpus grows in fuzz/corpus/<target> and a crash lands in fuzz/artifacts/<target> (both
# git-ignored); `cargo +nightly fuzz run <target> <crash file>` reproduces one. -rss_limit_mb makes a
# parser that allocates without bound a finding instead of an out-of-memory kill.
#
# Seeds and dictionary: a target with a folder fuzz/seeds/<target> reads it as a second, read-only
# corpus (libFuzzer writes only to fuzz/corpus/<target>), and one with fuzz/dictionaries/<target>.dict
# gets it as -dict. The three parser targets have both: without a valid header (map), a keyed envelope (save)
# or a valid container (archive) to start from, the fuzzer stays at the first checks (fuzz_map: 42
# edges in 20 s without, about 1,700 with). The seeds are written by tests, not by hand, from the
# builders the unit tests use: `just t wolf-parsers --run-ignored only -E 'test(regenerate_the_fuzz_seeds)'`
# (the archive target keeps one unencrypted seed here; the others are kept in the private repository).
[group('audit')]
[doc('Run one libFuzzer target for SECONDS (fuzz_map, fuzz_save, fuzz_dx_archive, fuzz_savestate; needs nightly)')]
fuzz-parsers TARGET SECONDS="60":
    #!/usr/bin/env bash
    set -euo pipefail
    corpus=(fuzz/corpus/{{TARGET}})
    mkdir -p "${corpus[0]}"
    if [ -d fuzz/seeds/{{TARGET}} ]; then corpus+=(fuzz/seeds/{{TARGET}}); fi
    flags=(-max_total_time={{SECONDS}} -rss_limit_mb=2048)
    if [ -f fuzz/dictionaries/{{TARGET}}.dict ]; then flags+=(-dict=fuzz/dictionaries/{{TARGET}}.dict); fi
    {{slot}}cargo +nightly fuzz run {{TARGET}} "${corpus[@]}" -- "${flags[@]}"

# Miri executes the unit tests of a crate on an interpreter that reports undefined behaviour:
# out-of-bounds or dangling accesses, invalid values, data races. wolf-parsers (untrusted bytes in)
# and wolf-core have no `unsafe` in their library code (both carry `forbid(unsafe_code)`), so a
# finding would be in a dependency or in a std-library use that is wrong.
#
# Miri is 10 to 100 times slower than a test run, so each crate has a scope (measured: the whole
# wolf-parsers lib suite ran over 25 minutes on 4 jobs, no undefined behaviour in the 165 tests that
# finished): wolf-parsers runs everything but the test that walks the local
# corpus; wolf-core runs its `save::` tests, the loader of untrusted save files, without
# `save::state_tests` (its truncation sweeps take over ten minutes each; the fuzz_save target covers
# that ground). A crate this
# recipe does not know is refused. EXTRA goes to nextest: `-j 6` bounds the memory (each Miri
# process takes several hundred MB), `-E 'test(~save_cipher)'` narrows a run further.
# -Zmiri-disable-isolation lets the tests read their fixtures. Needs nightly with the miri component
# (rustup +nightly component add miri) and cargo-nextest.
[group('audit')]
[doc('Run the untrusted-input unit tests of wolf-parsers or wolf-core under Miri (needs nightly)')]
miri CRATE="wolf-parsers" *EXTRA:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{CRATE}}" in
        wolf-parsers) scope='not test(~local_corpus)' ;;
        wolf-core) scope='test(/^save::/) and not test(/^save::state_tests::/)' ;;
        *) echo "miri: no scope for {{CRATE}} (wolf-parsers, wolf-core)" >&2; exit 2 ;;
    esac
    MIRIFLAGS="-Zmiri-disable-isolation" {{slot}}cargo +nightly miri nextest run --profile ci -p {{CRATE}} --lib -E "$scope" {{EXTRA}}

# Counts the `unsafe` the workspace and its dependencies contain. Needs cargo-geiger
# (cargo install cargo-geiger --locked); without it, the recipe prints how to get it.
[group('audit')]
[doc('Report unsafe code in the workspace and its dependencies (cargo-geiger)')]
geiger:
    @if command -v cargo-geiger >/dev/null 2>&1; then \
        cargo geiger --workspace; \
    else \
        echo "cargo-geiger not found. Install: cargo install cargo-geiger --locked"; \
    fi

# What takes the space in a release build of the desktop binary. Needs cargo-bloat
# (cargo install cargo-bloat --locked); without it, the recipe prints how to get it.
[group('audit')]
[doc('Show what makes up the release binary size (cargo-bloat)')]
bloat:
    @if command -v cargo-bloat >/dev/null 2>&1; then \
        cargo bloat --release -p wolf-desktop --crates; \
    else \
        echo "cargo-bloat not found. Install: cargo install cargo-bloat --locked"; \
    fi

# Line coverage of the workspace tests. Needs cargo-llvm-cov and the llvm-tools component
# (cargo install cargo-llvm-cov --locked; rustup component add llvm-tools-preview); without
# them, the recipe prints how to get them. EXTRA: for example --html.
[group('audit')]
[doc('Measure test coverage of the workspace (cargo-llvm-cov)')]
coverage *EXTRA:
    @if command -v cargo-llvm-cov >/dev/null 2>&1; then \
        cargo llvm-cov --workspace {{EXTRA}}; \
    else \
        echo "cargo-llvm-cov not found. Install: cargo install cargo-llvm-cov --locked && rustup component add llvm-tools-preview"; \
    fi

# The line coverage of the two crates that read untrusted bytes and run the game rules, with the test
# code itself left out (a test file always runs, so counting it would inflate the figure). It
# fails when the figure falls under FLOOR percent: raise FLOOR when the coverage rises; lower it only
# for a stated reason in the commit (code removed, a measured drop that is accepted), never just
# to make a run pass. The weekly workflow runs it; the summary and the lcov report are written
# to target/llvm-cov/. The tests run under nextest, the project's runner (as `just test-fast`).
# Needs cargo-llvm-cov, cargo-nextest and the llvm-tools component, as `just coverage`.
[group('audit')]
[doc('Fail when the line coverage of wolf-parsers and wolf-core falls under the floor (cargo-llvm-cov)')]
coverage-gate FLOOR="95":
    #!/usr/bin/env bash
    set -euo pipefail
    ignore='(/tests/|/tests\.rs$|_tests\.rs$|/test_support\.rs$|_fixture\.rs$|/examples/)'
    mkdir -p target/llvm-cov
    {{slot}}cargo llvm-cov nextest --profile ci -p wolf-parsers -p wolf-core --no-report
    cargo llvm-cov report --ignore-filename-regex "$ignore" --lcov --output-path target/llvm-cov/lcov.info
    cargo llvm-cov report --ignore-filename-regex "$ignore" --fail-under-lines {{FLOOR}} | tee target/llvm-cov/summary.txt
# Mutation testing of wolf-core (cargo-mutants, configured by .config/mutants.toml): each mutant is the
# engine's code changed one small way, and a test run that still passes ("missed") shows a line that
# the tests execute but do not check. Coverage cannot see that. The whole crate is about 8,600 mutants
# and each one rebuilds and relinks the tests (about a minute), so run a file, never the crate:
#   just mutants --file crates/wolf-core/src/interpreter/opcodes_control.rs
# The results are in target/mutants/mutants.out/ (missed.txt lists what to fix). Needs
# `cargo install cargo-mutants --locked` and cargo-nextest.
[group('audit')]
[doc('Mutation-test wolf-core (cargo-mutants); pass --file FILE or --in-diff to bound the run')]
[positional-arguments]
mutants *ARGS:
    {{slot}}cargo mutants --config .config/mutants.toml -p wolf-core --output target/mutants "$@"
# Lists the mutants without running a test; same filters as `just mutants`.
[group('audit')]
[doc('List the mutants of wolf-core without running tests')]
[positional-arguments]
mutants-list *ARGS:
    cargo mutants --config .config/mutants.toml -p wolf-core --list "$@"
# One slice K/N of the whole crate, K counted from 0 (round-robin, so each slice samples every file). The manual
# mutants workflow runs the 48 slices in parallel; run one here only to reproduce a CI result.
[group('audit')]
[doc('Mutation-test one slice K/N of wolf-core (what a slice of the CI workflow runs)')]
mutants-shard SHARD:
    {{slot}}cargo mutants --config .config/mutants.toml -p wolf-core --output target/mutants --shard {{SHARD}} --sharding round-robin

# --- docs ---------------------------------------------------------------------------------------

# Full documentation portal: mdBook manual, Web Player (wasm32), Rustdoc API Hub, and code coverage.
# Assembles all subsystems into docs/public/book/ and starts the local portal server on http://localhost:PORT/EasyWolf/
[group('docs')]
[doc('Build the full portal (manual, web player, api hub, coverage) and serve it')]
docs PORT="8080" *EXTRA:
    python3 tools/build_docs.py --serve --port {{PORT}} {{EXTRA}}

# Builds all subsystems into docs/public/book/ statically without starting a server.
# Pass --coverage to run cargo llvm-cov test suite, or --fast to skip wasm/coverage builds.
[group('docs')]
[doc('Assemble the full documentation portal into docs/public/book/')]
docs-build *EXTRA:
    python3 tools/build_docs.py {{EXTRA}}

# Fast documentation build focusing on code coverage (skips wasm player and rustdoc rebuilds).
[group('docs')]
[doc('Build code coverage report for the docs fast (skips wasm player & api docs)')]
docs-cov *EXTRA:
    python3 tools/build_docs.py --no-wasm --no-api --coverage {{EXTRA}}

# Fast interactive dev server with hot-reload for authoring documentation in docs/public/.
[group('docs')]
[doc('Interactive live-reloading dev server for documentation authoring')]
docs-dev PORT="3000":
    python3 tools/build_docs.py --fast --serve --port {{PORT}}

# Serves the already-built portal from docs/public/book/ without rebuilding.
[group('docs')]
[doc('Serve the built documentation portal without rebuilding')]
docs-serve PORT="8080":
    python3 tools/serve_docs.py --port {{PORT}}

# Runs headless Chromium Playwright QA (desktop & mobile, dark & light) over docs/public/book/.
[group('docs')]
[doc('Run live desktop/mobile Playwright QA across the built docs portal')]
qa-docs:
    python3 tools/qa_docs_portal.py

# --- maintenance --------------------------------------------------------------------------------

[group('maintenance')]
[doc('Use the project git hooks (.githooks) unless a hooks path is already set')]
setup-hooks:
    git config --get core.hooksPath || git config core.hooksPath .githooks

# A plugin is a crate named `wolf-plugin` in the git-ignored plugins/<name>/ that replaces
# crates/wolf-plugin, the container readers of every player front end, in every build of this
# checkout (desktop, web, Android). tools/plug.py says what plugging writes.
[group('maintenance')]
[doc('Build every front end with the plugin in plugins/NAME (default: the plugged or only one)')]
plug name="":
    @python3 tools/plug.py plug {{quote(name)}}

[group('maintenance')]
[doc('Build with the built-in container readers again')]
unplug:
    @python3 tools/plug.py unplug

[group('maintenance')]
[doc('Say which plugin the builds use: plugged, stale (run just plug) or not plugged')]
plugged:
    @python3 tools/plug.py status

[group('maintenance')]
[doc('Use the project commit message template (.gitmessage)')]
setup-commit-template:
    git config commit.template .gitmessage

[group('maintenance')]
[doc('Remove build artifacts')]
clean:
    cargo clean

# target/ only grows: Cargo keeps a build of each crate for every configuration it compiled it with
# (features, profile, target, flags, compiler version) and never deletes one, so a toolchain update or
# a dependency bump leaves a full old copy behind. This prints the size and, past LIMIT GB, warns with
# the largest folders and how to reclaim them. It never fails the caller (the pre-push hook runs it).
# LIMIT defaults to EASYWOLF_TARGET_WARN_GB, else 80.
[group('maintenance')]
[doc('Print the size of target/ and warn when it passes LIMIT GB')]
target-size LIMIT=env_var_or_default("EASYWOLF_TARGET_WARN_GB", "80"):
    #!/usr/bin/env bash
    set -euo pipefail
    dir="${CARGO_TARGET_DIR:-target}"
    limit="{{LIMIT}}"
    if ! [[ "$limit" =~ ^[0-9]+$ ]]; then
        echo "target-size: LIMIT is a whole number of GB, not '$limit'" >&2
        exit 2
    fi
    if [ ! -d "$dir" ]; then
        echo "target-size: no $dir/ yet"
        exit 0
    fi
    # du -k is portable (GNU and BSD); 1 GB = 1048576 KiB.
    gb=$(( $(du -sk "$dir" | cut -f1) / 1048576 ))
    if [ "$gb" -le "$limit" ]; then
        echo "target-size: $dir/ is $gb GB (warning past $limit GB)"
        exit 0
    fi
    echo "WARNING [target-size]: $dir/ is $gb GB, past the $limit GB limit. Largest folders (GB):" >&2
    du -sk "$dir"/*/ 2>/dev/null | sort -rn | head -n 5 \
        | awk '{ printf "  %5.1f  %s\n", $1 / 1048576, $2 }' >&2
    echo "Reclaim it with 'just clean' (the next build is cold; sccache brings back most dependencies)," >&2
    echo "or drop one tree: 'cargo clean --release', 'cargo clean --target wasm32-unknown-unknown'." >&2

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
