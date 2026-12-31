# Building EasyWolf from Source

Set up a local Rust development environment, compile EasyWolf for desktop, web, or Android, and run the workspace quality gates.

> [!TIP]
> **Only want to package a game?** You do not need Rust or any build tools. Use the released EasyWolf desktop app instead: see [Package Your Game](package_your_game.md).

## Prerequisites and Toolchain

EasyWolf builds with **Rust 1.101.0** (edition 2024) and denies `unsafe` code workspace-wide except for narrow, documented platform FFI blocks (see [Unsafe code](../contributing_workflow.md#unsafe-code)).

### 1. Rust Toolchain

Install Rust via [rustup.rs](https://rustup.rs/), then run this in your checkout. It installs the version [`rust-toolchain.toml`](https://github.com/Mysterken/EasyWolf/blob/master/rust-toolchain.toml) names, with formatting, linting, and the WebAssembly and Android targets:

```bash
rustup toolchain install
```

### 2. Platform Dependencies

<div class="platform-tabs" data-sync="platform">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="linux">Linux / SteamOS</button>
    <button class="tab-btn" data-tab="windows">Windows</button>
    <button class="tab-btn" data-tab="macos">macOS</button>
    <button class="tab-btn" data-tab="android">Android</button>
  </div>
  <div class="tab-content active" data-tab="linux">
    <p>Install development headers for <strong>ALSA</strong> (audio), <strong>udev</strong> (gamepads), <strong>XKB</strong> (keyboard), and <strong>Fontconfig</strong> (system fonts):</p>
    <p><strong>Ubuntu / Debian / SteamOS:</strong></p>
    <pre><code class="language-bash">sudo apt-get update
sudo apt-get install -y libasound2-dev libudev-dev libxkbcommon-x11-dev libfontconfig1-dev pkg-config python3 python3-yaml</code></pre>
    <p><strong>Fedora / RHEL:</strong></p>
    <pre><code class="language-bash">sudo dnf install -y alsa-lib-devel systemd-devel libxkbcommon-x11-devel fontconfig-devel pkgconf-pkg-config python3 python3-pyyaml</code></pre>
    <p><strong>Arch Linux / Manjaro:</strong></p>
    <pre><code class="language-bash">sudo pacman -S --needed alsa-lib systemd-libs libxkbcommon fontconfig pkgconf python python-pyyaml</code></pre>
    <p><strong>Gamepad note:</strong> Linux builds enable the <code>linux-gamepad</code> feature (<code>gilrs</code> / evdev), which links <code>libudev</code>. To build without <code>libudev</code>, run <code>cargo build --release -p wolf-desktop --no-default-features --features archive-7z,archive-rar</code>. Windows and macOS support gamepads with no extra packages.</p>
    <p><strong>Faster linking (optional):</strong> Install <code>mold</code> and <code>clang</code>, then export the per-target linker flag (do not set global <code>RUSTFLAGS</code>, which overrides WebAssembly's <code>+simd128</code> flag):</p>
    <pre><code class="language-bash">sudo apt-get install -y mold clang
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C linker=clang -C link-arg=-fuse-ld=mold"</code></pre>
  </div>
  <div class="tab-content" data-tab="windows">
    <p>Windows builds use native <strong>WASAPI</strong> audio and <strong>DirectX 12 / Vulkan</strong> graphics. Install Rust, Visual Studio C++ Build Tools, Git, and Python:</p>
    <pre><code class="language-powershell">winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools
winget install Git.Git
winget install Python.Python.3.12</code></pre>
    <p><strong>Faster linking (optional):</strong></p>
    <pre><code class="language-powershell">$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C linker=rust-lld.exe"</code></pre>
  </div>
  <div class="tab-content" data-tab="macos">
    <p>macOS builds use native <strong>CoreAudio</strong> and <strong>Metal</strong>. Install Apple's Command Line Tools:</p>
    <pre><code class="language-bash">xcode-select --install</code></pre>
  </div>
  <div class="tab-content" data-tab="android">
    <p>Android builds require JDK (<code>javac</code>), Android SDK (<code>platforms;android-34</code>, <code>build-tools;34.0.0</code>), Android NDK r26+ (install via Android Studio or <code>sdkmanager</code>), and <code>cargo-apk</code>:</p>
    <pre><code class="language-bash">cargo install cargo-apk --locked
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_ROOT="$ANDROID_HOME/ndk/&lt;your-ndk-version&gt;"
export ANDROID_NDK_HOME="$ANDROID_NDK_ROOT"</code></pre>
  </div>
</div>

### 3. Command Runner and Build Tools

EasyWolf uses [`just`](https://github.com/casey/just) for workspace recipes, [`wasm-bindgen-cli`](https://crates.io/crates/wasm-bindgen-cli) (pinned to the `wasm-bindgen` version in `Cargo.lock`) for the browser build, [`uv`](https://docs.astral.sh/uv/) for `just lint-extra` / `just check`, and Python 3 for packaging and linters:

```bash
cargo install just --locked
cargo install wasm-bindgen-cli --version 0.2.130 --locked
python3 -m pip install --quiet pyyaml --break-system-packages 2>/dev/null || python3 -m pip install --quiet pyyaml
```

### 4. Optional Development Tools

- **`cargo-nextest`**: Runs workspace tests in parallel (`cargo install cargo-nextest --locked`); `just test-fast` picks it up automatically.

- **`sccache`**: Caches dependency builds across clean checkouts and worktrees (`cargo install sccache --locked --no-default-features`; set `EASYWOLF_SCCACHE=0` to disable).

- **`cargo-machete` / `cargo-deny`**: Unused dependency (`just machete`) and license/advisory (`just deny`) checks.

- **`gitleaks`**: Secret scanning (`just secrets` and pre-commit hook).

- **`mdbook`**: Live documentation server (`cargo install mdbook --locked`, used by `just docs-dev`).

## Cloning and Compiling

```bash
git clone https://github.com/Mysterken/EasyWolf.git
cd EasyWolf
```

### Workspace Crates

| Crate | Role |
| :--- | :--- |
| `crates/wolf-parsers` | Stateless binary decoders (`.dat`, `.mps`, `.project`, `.sav`, `.wolf`). Zero OS dependencies. |
| `crates/wolf-core` | Platform-agnostic 60 UPS Event VM, state machine, collision physics, and variable store. |
| `crates/wolf-render` | CPU software and WGPU hardware 2D tilemap, sprite, typography, and picture rasterizer. |
| `crates/wolf-video` | Video decoders (Ogg Theora, H.264 MP4, AVI) and the player that paces them. |
| `crates/wolf-host` | Platform abstraction layer: VFS, archive mounting, audio/MIDI mixing, settings, and custom controls. |
| `crates/wolf-ui` | Compiled Slint UI components (launcher, settings modal, touch editor, developer HUD). |
| `crates/wolf-host-ui` | Slint UI host bridges keeping `slint` decoupled from headless `wolf-host` and `wolf-tools`. |
| `crates/wolf-text` | The text of menus and messages, one table per language. |
| `crates/wolf-native` | What the desktop and Android players share: the sound player. |
| `crates/wolf-desktop` | Native desktop player (`winit`, `wgpu`, `softbuffer`) and headless `--pack` CLI. |
| `crates/wolf-web` | WebAssembly browser player (`wasm32-unknown-unknown`) with HTTP Range streaming. |
| `crates/wolf-android` | Android `NativeActivity` player (`aarch64-linux-android`) with AAudio and touch/gamepad support. |
| `crates/wolf-packer` | Zero-toolchain game repacker targeting released EasyWolf runtimes. |
| `crates/wolf-tools` | Headless QA audits, fuzzers, golden comparison, typography inspection, and map export binaries. |

The [API reference](https://mysterken.github.io/EasyWolf/api/) documents each crate.

### Parser Feature: `default-framing`

`wolf-parsers` enables the **`default-framing`** feature by default to read standard runtime archives. To build `wolf-parsers` with empty defaults (opening archives only via user-supplied `keys.toml` entries):

```bash
cargo build -p wolf-parsers --no-default-features
```

See [Optional Local `keys.toml`](../guides/packaging_assets.md#2-optional-local-keystoml-additive-extension) for details.

### Building Desktop, Web, and Android

<div class="interactive-command-builder" id="build-command-builder">
  <div class="builder-header-row">
    <div class="builder-header">Interactive Build &amp; Check Command Generator</div>
    <div class="builder-actions">
      <button type="button" class="builder-action-btn" data-action="reset">Reset</button>
      <button type="button" class="builder-action-btn primary" data-action="copy">Copy</button>
    </div>
  </div>
  <div class="builder-mode-tabs">
    <button type="button" class="widget-submode-btn active" data-mode="desktop">Desktop</button>
    <button type="button" class="widget-submode-btn" data-mode="web">Web / WASM</button>
    <button type="button" class="widget-submode-btn" data-mode="android">Android APK</button>
    <button type="button" class="widget-submode-btn" data-mode="check">Quality Gates</button>
  </div>
  <div class="builder-grid">
    <!-- Desktop mode (order: profile -> game -> --renderer) -->
    <div class="builder-field checkboxes" data-modes="desktop">
      <label><input type="checkbox" id="bld-release"> Release build (<code>--release</code> / <code>just desktop</code>)</label>
    </div>
    <div class="builder-field" data-modes="desktop">
      <label for="bld-desktop-game">Game Path or Archive (optional):</label>
      <input type="text" id="bld-desktop-game" value="" placeholder="Leave blank to compile only">
    </div>
    <div class="builder-field" data-modes="desktop" data-field="bld-renderer" hidden>
      <label for="bld-renderer"><code>--renderer</code>:</label>
      <select id="bld-renderer">
        <option value="auto">auto</option>
        <option value="wgpu">wgpu</option>
        <option value="software">software</option>
      </select>
    </div>
    <!-- Web / WASM mode (order: recipe -> PORT -> GAME) -->
    <div class="builder-field" data-modes="web">
      <label for="bld-web-mode">Web Recipe:</label>
      <select id="bld-web-mode">
        <option value="web">just web</option>
        <option value="web-serve">just web-serve</option>
        <option value="web-drop">just web-drop</option>
        <option value="web-stream">just web-stream</option>
      </select>
    </div>
    <div class="builder-field" data-modes="web" data-field="bld-web-port" hidden>
      <label for="bld-web-port">Local Port (<code>PORT</code>):</label>
      <input type="text" id="bld-web-port" value="8080">
    </div>
    <div class="builder-field" data-modes="web" data-field="bld-web-game">
      <label for="bld-web-game">Game Data Folder (optional):</label>
      <input type="text" id="bld-web-game" value="" placeholder="e.g. path/to/game/Data">
    </div>
    <!-- Android mode (order: variant -> GAME -> COMPRESS) -->
    <div class="builder-field" data-modes="android">
      <label for="bld-android-flavor">APK Variant:</label>
      <select id="bld-android-flavor">
        <option value="apk-storage">just apk-storage</option>
        <option value="apk">just apk</option>
      </select>
    </div>
    <div class="builder-field" data-modes="android" data-field="bld-android-game" hidden>
      <label for="bld-android-game">Game Data Folder (<code>GAME</code>):</label>
      <input type="text" id="bld-android-game" value="" placeholder="path/to/game/Data">
    </div>
    <div class="builder-field" data-modes="android" data-field="bld-compress" hidden>
      <label for="bld-compress"><code>COMPRESS</code>:</label>
      <select id="bld-compress">
        <option value="none">none</option>
        <option value="lossless">lossless</option>
        <option value="balanced">balanced</option>
        <option value="lossy">lossy</option>
      </select>
    </div>
    <!-- Quality Gates mode -->
    <div class="builder-field" data-modes="check">
      <label for="bld-gate">Verification Recipe:</label>
      <select id="bld-gate">
        <option value="check">just check</option>
        <option value="quick">just quick</option>
        <option value="test-fast">just test-fast</option>
        <option value="lint-docs-strict">just lint-docs --report --strict</option>
        <option value="doc-check">just doc-check</option>
        <option value="qa-docs">just qa-docs</option>
      </select>
    </div>
  </div>
  <div class="builder-output">
    <pre><code class="language-bash hljs">just build</code></pre>
  </div>
  <div class="builder-explain"></div>
</div>

**Desktop (debug and release):**

```bash
# Debug build (workspace crates compile at opt-level = 3; tests use opt-level = 1)
just build

# Optimized release desktop binary (target/release/wolf-desktop[.exe])
cargo build --release -p wolf-desktop

# Build and launch a game directly (extra flags forward to wolf-desktop)
just desktop /path/to/game
just desktop /path/to/game --renderer software
```

Starting `wolf-desktop` with no game path opens the Console Shelf launcher.

**WebAssembly (`wolf-web`):**

```bash
# Build into crates/wolf-web/pkg
just web

# Build and serve locally at http://localhost:8080/play/
just web-serve PORT=8080
```

**Android (`wolf-android`):**

Always package Android APKs with the `just` recipes (or `tools/package_apk.py`) rather than running `cargo apk build` directly. Raw `cargo-apk` output omits `classes.dex` (`EasyWolfActivity`) and `assets/soundfont.sf2` and will not boot.

```bash
# Build the All-files-access multi-game launcher APK (dist/android/easywolf.apk)
just apk-storage

# Build a standalone APK bundled with a single game
just apk GAME=path/to/game
```

## Running Quality Gates

### Full Gate (`just check`) and Fast Inner Loop (`just quick`)

Run `just check` before opening a pull request:

```bash
just check
```

`just check` runs all eleven verification recipes in order:

1. `fmt-check`: `cargo fmt -- --check`
2. `lint`: `cargo clippy --workspace --all-targets -- -D warnings`
3. `lint-lib`: `cargo clippy -p wolf-core -p wolf-parsers --lib -- -D warnings` (enforces core `deny` lints without dev-dependency features)
4. `doc-check`: `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
5. `lint-boundaries`: `python3 tools/lint_boundaries.py` (enforces frontend/core separation and clean-room source boundaries)
6. `lint-complexity`: `python3 tools/lint_complexity.py` (file size and function complexity caps)
7. `lint-docs`: `python3 tools/lint_public_docs.py` (public documentation hygiene and relative link integrity)
8. `lint-extra`: `ruff`, `typos`, `shellcheck`, `actionlint`, and `zizmor` via `uvx`
9. `test-fast`: Parallel workspace unit and integration tests (`cargo-nextest` when installed)
10. `test-tools`: `python3 tools/run_tool_tests.py` (all Python tool test suites)
11. `wasm-check`: Type-check and clippy for `wasm32-unknown-unknown`

For fast feedback during editing (skips unit tests and `lint-extra`), run:

```bash
just quick
```

Checks outside the full gate:

| Command | Purpose |
| :--- | :--- |
| `just audit-mem` | Checks steady-state memory against allocation ceilings |
| `just fuzz-smoke` | Builds the parser fuzzers and runs each briefly ([Fuzzing](../guides/contrib_fuzzing.md)) |
| `just coverage` | Line-by-line coverage report with `cargo llvm-cov` |

### Targeted Tests and Build Concurrency (`cargo-slot`)

To run only the crates or tests affected by your changes:

```bash
# Run tests for one crate or filter expression
just t wolf-core -E 'test(opcode_variables::)'
just t wolf-host -E 'test(tap_walk)'

# Run tests only for modified crates (and their reverse dependencies)
just test-changed
just test-changed --no-rdeps
```

Integration tests for `wolf-core`, `wolf-host`, and `wolf-parsers` are grouped into a single test binary per crate (`crates/<crate>/tests/it/main.rs`), so tests are addressed as `<file>::<test>`.

Heavy Cargo recipes run through `tools/cargo-slot.sh`, which caps concurrent Cargo builds on the machine (`EASYWOLF_SLOTS` and `EASYWOLF_JOBS`, configurable in `.config/local.env` or `~/.config/easywolf/build.env`). Set `EASYWOLF_SLOTS=99` to disable slot waiting on a dedicated machine.

On native Windows, where `flock` does not exist, the same script hands the command to `tools/machine_lock.py`. It keeps one machine-wide lock under `%LOCALAPPDATA%\EasyWolf\locks` and, before it starts the command, waits until at least 3 GiB of RAM is free (`EASYWOLF_MIN_FREE_GIB`, `0` turns the check off; `EASYWOLF_RAM_WAIT_S` bounds the wait). While it waits it names the process that holds the lock. A holder that exits or crashes frees the lock at once.

The lock covers compiling, not running. For a recipe that runs a tool (`cargo run --bin`: audits, sweeps, `golden-game`, `test-eras`, the corpus check), the script builds under the lock, frees it, waits for free RAM and runs a copy of the binary kept in `target/<profile>/.run/`. Other worktrees build in their own `target/`, so they cannot replace a running tool. These keep the lock until they exit: `cargo test` and `cargo nextest` (building and running are one command), and `bench`, whose timings a parallel build would skew. The `game` lock is separate and unchanged. `just slot= <recipe>` bypasses it. Python tools use `machine_lock("game")` the same way to run one game executable at a time.

### Game-Agnostic Tests vs. Official Sample Tests

- **Tier 1 (`just check` / `just test-tier1`):** Requires no external games or downloads. Tests build synthetic fixtures in memory or read small synthetic data in `crates/wolf-parsers/tests/fixtures/`. Running `EASYWOLF_FIXTURES=/nonexistent just test-fast` verifies zero external game files are touched.

- **Tier 2 (`just setup-samples` + `just test-samples`):** Downloads the two official free sample projects (Japanese 3.736 and English 3.691), verifies their pinned SHA-256 checksums, and freezes `Data/` and `Game.exe` read-only into a gitignored local fixture cache. No sample files are committed to git, and `cargo build`/`cargo test` never perform network downloads. If automatic downloads are blocked, pass local archives via `python3 tools/setup_samples.py --ja-zip <path> --en-zip <path>`.

> [!NOTE]
> Running `just test-samples` fails on any unexpected `skipped:` line (only environment-dependent skips listed in `tools/samples_allowed_skips.txt`, such as a missing system SoundFont, are permitted).

## Building and Checking the Documentation Portal

```bash
# Check public documentation hygiene and relative links
just lint-docs

# Assemble the portal into docs/public/book/ without rebuilding Rustdoc
python3 tools/build_docs.py --fast

# Build the full portal (mdBook, Web Player, Rustdoc, coverage) and serve on localhost:8080
just docs

# Live-reloading mdBook preview on localhost:3000
just docs-dev
```

---

## Next Steps

- Learn how to add VM opcodes and run regression tests in [Contributor & Debugging Workflows](../contributing_workflow.md).

- Review crate boundaries and data flow in [Architecture & Subsystems](../architecture.md).

- Inspect binary formats in [Technical Reference](../formats.md).
