# Building EasyWolf from Source

This tutorial guides you step-by-step through setting up your development environment, compiling all workspace crates, and verifying your build with automated quality gates.

> [!TIP]
> **Only want to package a game?** You don't need any of this. The released desktop app builds Windows, Linux, macOS, Android and Web versions of a game by itself: see [Package Your Game](package_your_game.md).

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#prerequisites--toolchain">Prerequisites & Toolchain</a></li>
    <li><a href="#cloning-the-repository">Cloning the Repository</a></li>
    <li><a href="#compiling-workspace-crates">Compiling Workspace Crates</a></li>
    <li><a href="#running-the-quality-gates">Running the Quality Gates</a></li>
    <li><a href="#building--previewing-the-documentation-portal">Building & Previewing the Documentation Portal</a></li>
    <li><a href="#next-steps">Next Steps</a></li>
  </ul>
</details>

By the end of this tutorial, you will have a working local build and the tools needed to contribute to or debug the engine.

## Prerequisites & Toolchain

EasyWolf is written in idiomatic Rust (edition 2024). The workspace denies `unsafe` code by default and allows it only through local, commented exceptions, such as operating system calls (see [Unsafe code](../contributing_workflow.md#unsafe-code)). Before building, verify that you have the Rust toolchain, build runner, and platform system headers installed.

### 1. Rust Compiler & Target Toolchain

Install the Rust stable toolchain via [rustup.rs](https://rustup.rs/):

```bash
# Ensure Rust 1.99+ stable is active
rustup default stable
rustup update stable

# Install standard linting and formatting components
rustup component add clippy rustfmt

# Install the WebAssembly target (mandatory for `just check`)
rustup target add wasm32-unknown-unknown
```

### 2. System Headers & Dependencies by Platform

<div class="platform-tabs" data-sync="platform">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="linux">🐧 Linux / SteamOS</button>
    <button class="tab-btn" data-tab="windows">🪟 Windows</button>
    <button class="tab-btn" data-tab="macos">🍎 macOS</button>
    <button class="tab-btn" data-tab="android">🤖 Android</button>
  </div>
  <div class="tab-content active" data-tab="linux">
    <p>Hardware rasterization and audio playback require development headers for <strong>ALSA</strong> (audio), <strong>udev</strong> (gamepads), <strong>XKB</strong> (keyboard mapping), and <strong>Fontconfig</strong> (system font resolution):</p>
    <p><strong>Ubuntu / Debian / SteamOS:</strong></p>
    <pre><code class="language-bash">sudo apt-get update
sudo apt-get install -y libasound2-dev libudev-dev libxkbcommon-x11-dev libfontconfig1-dev pkg-config python3 python3-yaml</code></pre>
    <p><strong>Physical gamepads:</strong> on Linux the desktop player reads gamepads, and rumbles the ones with force feedback, through <code>gilrs</code> (evdev). The <code>linux-gamepad</code> feature is on by default and links the udev library, hence <code>libudev-dev</code> above (<code>systemd-devel</code> on Fedora, <code>systemd-libs</code> on Arch). A build without that package turns it off: <code>cargo build --release -p wolf-desktop --no-default-features --features archive-7z,archive-rar</code>. Windows and macOS builds always read gamepads, with no extra package.</p>
    <p><strong>Fedora / RHEL:</strong></p>
    <pre><code class="language-bash">sudo dnf install -y alsa-lib-devel systemd-devel libxkbcommon-x11-devel fontconfig-devel pkgconf-pkg-config python3 python3-pyyaml</code></pre>
    <p><strong>Arch Linux / Manjaro:</strong></p>
    <pre><code class="language-bash">sudo pacman -S --needed alsa-lib systemd-libs libxkbcommon fontconfig pkgconf python python-pyyaml</code></pre>
    <blockquote>
      <strong>Tip (High-Speed Linker):</strong> On Linux, installing <code>mold</code> and <code>clang</code> drastically speeds up iterative compile and link times (5–10×):
      <pre><code class="language-bash">sudo apt-get install -y mold clang
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C linker=clang -C link-arg=-fuse-ld=mold"</code></pre>
      Use the per-target variable rather than <code>RUSTFLAGS</code>: <code>RUSTFLAGS</code> replaces every per-target flag, including the WebAssembly SIMD (<code>+simd128</code>) flag the <code>justfile</code> and <code>crates/wolf-web/build.sh</code> give the web build.
    </blockquote>
  </div>
  <div class="tab-content" data-tab="windows">
    <p>Windows builds use native <strong>WASAPI</strong> for audio and <strong>DirectX 12 / Vulkan</strong> for graphics. The standard MSVC Rust toolchain requires the Microsoft C++ Build Tools (for the MSVC linker and Windows SDK):</p>
    <pre><code class="language-powershell"># Install Rust, Visual Studio Build Tools, Git, and Python
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools
winget install Git.Git
winget install Python.Python.3.12</code></pre>
    <blockquote>
      <strong>Tip (High-Speed Linker):</strong> On Windows, linking with <code>rust-lld.exe</code> significantly reduces link times:
      <pre><code class="language-powershell">$env:RUSTFLAGS="-C linker=rust-lld.exe"</code></pre>
    </blockquote>
  </div>
  <div class="tab-content" data-tab="macos">
    <p>macOS builds use native <strong>CoreAudio</strong> for sound and <strong>Metal</strong> for graphics. Install Apple's Command Line Tools:</p>
    <pre><code class="language-bash">xcode-select --install</code></pre>
  </div>
  <div class="tab-content" data-tab="android">
    <p>Android builds compile <code>crates/wolf-android</code> via the Android NDK and <code>cargo-apk</code>:</p>
    <pre><code class="language-bash"># 1. Add Android Rust target
rustup target add aarch64-linux-android
# 2. Install cargo-apk packager
cargo install cargo-apk --locked
# 3. Export Android SDK & NDK paths (ensure NDK r25+ is installed)
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.0.12077973"  # or your installed NDK path</code></pre>
  </div>
</div>

### 3. Build Runner & Tooling Dependencies

EasyWolf uses [`just`](https://github.com/casey/just) for streamlined development recipes, [`wasm-bindgen-cli`](https://crates.io/crates/wasm-bindgen-cli) for compiling the WebAssembly frontend, and Python 3 for repository linters and schema validators:

```bash
# 1. Install 'just' command runner
cargo install just --locked

# 2. Install 'wasm-bindgen-cli' (required for compiling wolf-web)
cargo install wasm-bindgen-cli --locked

# 3. Install PyYAML (if not installed via your system package manager above)
python3 -m pip install --quiet pyyaml --break-system-packages 2>/dev/null || python3 -m pip install --quiet pyyaml
```

### 4. Optional Performance & Quality Utilities

While not strictly required for standard builds, these utilities enhance testing and validation:
- **`cargo-nextest`**: Runs workspace tests in parallel with clean progress output (`cargo install cargo-nextest --locked`). `just test-fast` automatically uses nextest when present.
- **`sccache`**: Caches the compilation of dependencies on local disk, so a fresh worktree or a cleaned `target/` rebuilds in about 70 % of the time (`cargo install sccache --locked --no-default-features`). The `just` recipes use it automatically when it is installed (`EASYWOLF_SCCACHE=0` turns it off).
- **`cargo-machete`**: Detects unused dependencies across crates (`cargo install cargo-machete --locked`, run via `just machete`).
- **`cargo-deny`**: Checks licenses, security advisories, and bans (`cargo install cargo-deny --locked`, run via `just deny`).
- **`uv`**: Required by `just check`: `just lint-extra` runs ruff, typos, shellcheck, actionlint and zizmor through `uvx` at pinned versions (see [uv](https://docs.astral.sh/uv/)).
- **`gitleaks`**: Scans the git history for committed secrets (run via `just secrets`); the pre-commit hook also scans the staged changes when it is installed.
- **`mdbook`**: Runs the live documentation authoring server (`cargo install mdbook --locked`, run via `just docs-dev`).

---

## Cloning the Repository

Clone the repository and enter the workspace root:

```bash
git clone https://github.com/Mysterken/EasyWolf.git
cd EasyWolf
```

---

## Compiling Workspace Crates

The EasyWolf repository is organized as a clean-room, multi-crate Cargo workspace:

| Crate | Role & Target |
|:---|:---|
| `crates/wolf-parsers` | Stateless binary format decoders (`.dat`, `.mps`, `.project`, `.sav`). Pure Rust, zero OS dependencies. |
| `crates/wolf-core` | Platform-agnostic 60 UPS Event VM, game state machine, collision physics, and variable store. |
| `crates/wolf-render` | Software and hardware 2D tilemap and picture rasterizer with bit-exact blend math. |
| `crates/wolf-host` | Platform abstraction layer: VFS, archive mounting (`.zip`, `.7z`, `.rar`, `.wolf`), audio mixing, and input mapping. |
| `crates/wolf-ui` | The compiled Slint UI (settings modal, developer HUD, game launcher). Kept apart so the 11 MB of generated Rust is rebuilt only when a `.slint` file changes. |
| `crates/wolf-host-ui` | Slint UI host bridges (launcher controller, settings overlay, developer HUD) separating `slint` / `wolf-ui` from headless `wolf-host` and `wolf-tools`. |
| `crates/wolf-desktop` | Native desktop frontend (Windows, Linux, macOS) powered by `winit`, `softbuffer`, and `wgpu`. |
| `crates/wolf-web` | WebAssembly frontend (`wasm32-unknown-unknown`) with web worker audio and Clever Streaming asset pipelining. |
| `crates/wolf-android` | Android NativeActivity frontend (`aarch64-linux-android`) packaging direct touchscreen controls and storage permissions. |
| `crates/wolf-packer` | Zero-toolchain repacking of a game onto released EasyWolf runtimes. |
| `crates/wolf-tools` | Headless QA audit, fuzzer, golden comparison, typography, map export, and benchmark CLI binaries. |

### Parser Feature: `default-framing`

`wolf-parsers` compiles in the editor's standard runtime archive framing parameters through the **`default-framing`** Cargo feature, which is on by default. To build the parser crate with empty defaults (so archives open only with candidates that a user adds through an optional `keys.toml`):

```bash
cargo build -p wolf-parsers --no-default-features
```

The other workspace crates depend on `wolf-parsers` with its default features, so a full player build always includes the standard parameters unless those dependency entries are changed to `default-features = false`. See [Optional Local keys.toml](../guides/packaging_assets.md#2-optional-local-keystoml-additive-extension).

### Fast Incremental Build (Debug)

Compile the entire workspace in debug mode for rapid testing:

```bash
# Build all workspace crates
cargo build --workspace

# Or use the convenience recipe
just build
```

> [!NOTE]
> **Profile & Incremental Tuning:** Workspace crates compile at `opt-level = 3` in `[profile.dev]` so `just desktop-dev` and `golden_compare` run at full speed, while `[profile.test]` overrides workspace crates to `opt-level = 1` for fast incremental test rebuilds without sacrificing test runtime. Keep `incremental = true` in your local `.cargo/config.toml` (CI sets `CARGO_INCREMENTAL=0` for `sccache` sharing, whereas locally `sccache` still caches third-party dependencies alongside incremental workspace builds).

### Optimized Standalone Desktop Runner (Release)

Compile the production desktop player binary with Link-Time Optimization (LTO). The release profile optimizes for size (`opt-level = "z"`) except in the hot crates, which build with `opt-level = 3`: the engine (`wolf-core`, `wolf-parsers`, `wolf-render`, `wolf-host`) and the audio, MIDI, image and deflate decoders (see `[profile.release.package.*]` in the root `Cargo.toml`). The Slint UI and the packer stay size-optimized.

```bash
cargo build --release -p wolf-desktop
```

The compiled binary will be placed at:
- **Linux / macOS:** `target/release/wolf-desktop`
- **Windows:** `target/release/wolf-desktop.exe`

To compile and immediately launch a game using the release build:

```bash
just desktop /path/to/game
```

Any further words go to `wolf-desktop` as flags, for example `just desktop /path/to/game --renderer software`; `just desktop-dev` does the same for the debug build.

> [!TIP]
> If you launch `wolf-desktop` without specifying a game path, it will automatically open the interactive file picker allowing you to browse for a game directory or `.zip` archive. If you don't have a game handy, verify the runtime against synthetic engine fixtures using `just test-fixtures`.

### WebAssembly Frontend (`wolf-web`)

To compile the browser WebAssembly client into `crates/wolf-web/pkg`:

```bash
# Compile the wasm-bindgen package
just web

# Or compile and launch a local web server on port 8080:
just web-serve PORT=8080
```

Once running, navigate to `http://localhost:8080/play/` to access the drag-and-drop web player.

### Android NativeActivity APK

To compile the Android package (`crates/wolf-android`) into an installable `.apk`:

```bash
# Compile a standalone game APK (requires Android NDK)
just apk GAME=path/to/game

# Or build the blank multi-game launcher directly:
cargo apk build --release -p wolf-android
```

The output APK will be placed at `target/release/apk/wolf-android.apk` (or in `dist/android/` when packaged with `just apk`).

---

## Running the Quality Gates

EasyWolf maintains strict quality standards: zero compiler warnings, zero clippy warnings, zero architectural boundary violations, and 100% test pass rates across all targets.

### The Unified Quality Gate: `just check`

Run the complete quality gate before submitting code changes:

```bash
just check
```

Under the hood, `just check` executes seven sequential verification recipes:

```bash
# 1. Code formatting check (rustfmt)
cargo fmt -- --check

# 2. Strict static analysis (clippy warnings as errors)
cargo clippy --workspace --all-targets -- -D warnings

# 3. Rustdoc validation (fails on broken intra-doc links or unclosed HTML)
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# 4. Architectural boundary linter (prevents frontend gameplay leakage or decompiler addresses)
python3 tools/lint_boundaries.py

# 5. Full headless test suite (runs in parallel with nextest or cargo test)
just test-fast

# 6. Python tooling test suite (verifies atlas generation, schemas, and packaging scripts)
python3 tools/run_tool_tests.py

# 7. WebAssembly cross-compilation check
cargo check -p wolf-core -p wolf-host -p wolf-web --target wasm32-unknown-unknown
cargo clippy -p wolf-host -p wolf-web --target wasm32-unknown-unknown -- -D warnings
```

> [!NOTE]
> All 18 Python test suites must pass cleanly. Successful execution concludes with:
> `All 18 Python tool test suites passed in X.XXs.`

### Fast Inner-Loop Check: `just quick`

For rapid feedback while editing code, `just quick` runs formatting, clippy, boundary verification, and WebAssembly checks without running the unit test suite:

```bash
just quick
```

### Targeted Tests and the Resource Gate

A full run compiles and links the test binaries of every crate; on a small machine, or with several agents or worktrees building at once, it is the slowest and hungriest step. Prefer the narrowest run that covers the change:

```bash
# One crate, one integration-test file, or one name filter
just t wolf-core -E 'test(opcode_variables::)'
just t wolf-host -E 'test(tap_walk)'

# Only the crates the current diff can affect (plus their reverse dependencies)
just test-changed
just test-changed --no-rdeps      # just the crates that changed
```

The integration tests of `wolf-core`, `wolf-host` and `wolf-parsers` are one test binary per crate (`crates/<crate>/tests/it/main.rs` declares each file as a module, so a test is named `<file>::<test>`). A new test file goes into `tests/it/` and gets a `mod <file>;` line in `main.rs`. A test that needs a process of its own (a counting global allocator, a process-wide panic hook) stays a separate file in `tests/`.

The heavy recipes (`lint`, `test`, `test-fast`, `doc-check`, `wasm-check`, `t`, `test-changed`) run through `tools/cargo-slot.sh`, a machine-wide gate: at most `EASYWOLF_SLOTS` of them run at once (default: one per 3 GB of RAM and per 4 cores, at least 1; the largest compile, the Slint UI, takes about 2 GB and a rebuild after an engine edit about 0.9 GB), each with `CARGO_BUILD_JOBS=$EASYWOLF_JOBS` (default 4). Other commands wait with `cargo-slot: all slots busy, waiting`. Set `EASYWOLF_SLOTS=99` to switch the wait off on a machine of your own.

A machine keeps its own limits in a file of `KEY=VALUE` lines that `tools/cargo-slot.sh` reads: `.config/local.env` (git-ignored, this checkout) and `~/.config/easywolf/build.env` (every checkout and worktree of the user); an exported variable wins over the checkout's file, which wins over the user's file. Any variable is allowed, so the file also carries the nextest ones:
```text
EASYWOLF_SLOTS=2
EASYWOLF_JOBS=4
NEXTEST_PROFILE=quiet
NEXTEST_TEST_THREADS=6
```
The nextest profiles are in `.config/nextest.toml`: `default` (nothing tuned to one machine), `quiet` (the same run, printing only failures and the summary line) and `ci` (every failure of a run: `cargo nextest run --profile ci`).

### Testing: game-agnostic first, then the official samples

The tests come in three tiers; only the first two are in this repository.

**Tier 1, `just check` (no game, no download).** Unit, format, VM, rendering, UI, sideload and
save/load tests build their data in memory or read the synthetic projects under
`crates/wolf-parsers/tests/fixtures/`. They run on a clean checkout and pass with
`EASYWOLF_FIXTURES=/nonexistent`, which points the fixture helper at an empty folder:

```bash
just check                                   # the whole gate
EASYWOLF_FIXTURES=/nonexistent just test-fast   # Tier 1 only, proving no game is read
```

**Tier 2, the official sample games.** A few tests need real asset volume, real Shift-JIS and UTF-8
text, fonts or audio: they read the two official sample games, WOLF RPG Editor **3.736** (Japanese,
`sample_ja`) and the **3.691** English translation (`sample_en`). Install them once:

```bash
just setup-samples            # downloads both archives, checks them, freezes the data read-only
just test-samples             # runs the workspace and fails on any skipped test
```

`just setup-samples` runs `python3 tools/setup_samples.py`. It fetches
`https://www.silversecond.com/WolfRPGEditor/Data/WolfRPGEditor_3.736.zip` and
`https://github.com/WoditorTrans2000/WoditorTranslationGallery/releases/download/v3.691/en-US-2.zip`,
compares each with the SHA-256 pinned in the script (a re-released or newer archive stops there with
both checksums instead of failing a test later), extracts only `Data/` and `Game.exe` into
`.targets/sample_ja_raw/` and `.targets/sample_en_raw/`, and freezes them into
`.targets/fixtures/sample_ja/` and `sample_en/` with `tools/freeze_fixtures.py`. If the download is
blocked, fetch the archives with a browser and pass them: `python3 tools/setup_samples.py --ja-zip
~/Downloads/WolfRPGEditor_3.736.zip --en-zip ~/Downloads/en-US-2.zip`. `--ja-only`, `--en-only`,
`--force` (install again) and `--verify` (check the frozen copies, change nothing) are the other flags.

No sample file is committed, and `cargo build`, `cargo test` and `build.rs` never download
anything; the script is the only place that does. The tests never read a game folder directly:
a game run rewrites its own `Save/` folder, so a test names a fixture role,
`fixtures::path("sample_ja/Data")` (the helper is `test_support/fixtures.rs`), which checks the file
against the manifest and fails with `fixture changed: <path>, run tools/freeze_fixtures.py --refresh`
when it was edited. Without the samples (or with `EASYWOLF_FIXTURES` pointing at an empty folder) a
Tier 2 test prints `skipped: fixture <path> is not frozen` and counts as passed, so a plain run cannot
tell the skip from a pass; `just test-samples` runs the tests one at a time with their output shown and
fails on every `skipped:` line that `tools/samples_allowed_skips.txt` does not allow (a skip no data
avoids, such as a missing system SoundFont, is listed there with its reason).

**Tier 3, the private corpus,** is not part of this repository: sweeps over commercial and community
games, the editor's encryption packs and the saves a real `Game.exe` wrote live in the maintainer's
private `corpus-tests/` crate and need none of the above.


### Running Crate-Specific Tests

To test an individual subsystem during active development:

```bash
# Test the Event VM and collision physics
cargo test -p wolf-core

# Test binary parsers
cargo test -p wolf-parsers

# Run synthetic v2.24 & v3 fixture tests (no game assets required)
just test-fixtures
```

---

## Building & Previewing the Documentation Portal

EasyWolf provides first-class `just` recipes to build, serve, and develop the documentation portal (including the mdBook manual, Web Player, Rustdoc API Hub, and Code Coverage dashboard):

```bash
# Build the complete portal and serve it locally:
just docs

# Or launch the interactive live-reloading dev server for documentation editing:
just docs-dev

# Or assemble the static portal into docs/public/book/ without launching a server:
just docs-build

# Or serve an already-built portal from docs/public/book/ without rebuilding:
just docs-serve
```

- **Full Portal:** `http://localhost:8080/EasyWolf/`
- **Documentation Dev Server:** `http://localhost:3000`

---

## Next Steps

Now that you have built EasyWolf and verified all quality gates:
- Learn how to implement or debug opcodes in [Contributor & Debugging Workflows](../contributing_workflow.md).
- Explore crate relationships in [Architecture & Subsystems](../architecture.md).
- Inspect binary format structures in [Technical Reference](../formats.md).
