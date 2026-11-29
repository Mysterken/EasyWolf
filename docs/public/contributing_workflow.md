# Contributor and Developer Workflows

Welcome to EasyWolf development! This guide outlines how to set up your local development environment, use the quality gate loops, maintain architectural boundaries, and navigate specialized contributor workflows.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#prerequisites-and-toolchain-setup">Prerequisites and Toolchain Setup</a></li>
    <li><a href="#the-quality-gate-and-inner-loop">The Quality Gate and Inner Loop</a></li>
    <li><a href="#architectural-boundary-enforcement">Architectural Boundary Enforcement</a></li>
    <li><a href="#contributor-tracks">Contributor Tracks</a></li>
    <li><a href="#pull-requests-and-commit-conventions">Pull Requests and Commit Conventions</a></li>
    <li><strong>Subsections:</strong>
      <ul>
        <li><a href="guides/contrib_opcodes.html">Implementing VM Opcodes</a></li>
        <li><a href="guides/contrib_versions.html">Multi-Version Compatibility</a></li>
        <li><a href="guides/contrib_regression.html">Regression Audits & Visual Golden Comparison</a></li>
        <li><a href="guides/contrib_fuzzing.html">Fuzz Targets, Diagnostics & Logging</a></li>
      </ul>
    </li>
  </ul>
</details>

Related pages:
- [Building from Source](tutorials/building_from_source.md): Compiler, system libraries, and platform setup.
- [Codebase Architecture & Internals](codebase_internals.md): Subsystem breakdown and crate responsibilities.
- [Engine Execution Semantics](engine_semantics.md): Fixed simulation loop, event VM, and arithmetic rules.
- [CLI Tools & Runtime Flags](reference/cli_tools.md): Command-line packaging tools and environment variables.

---

## Prerequisites and Toolchain Setup

In addition to the Rust stable toolchain and standard build tools described in [Building from Source](tutorials/building_from_source.md), contributors need:

1. **The `just` Command Runner:**
   EasyWolf standardizes all build, test, audit, and packaging recipes through [`just`](https://github.com/casey/just):
   ```bash
   # Install just via cargo or your package manager
   cargo install just

   # View all available recipes categorized by subsystem
   just --list

   # Get help on a specific recipe
   just help check
   ```

2. **WebAssembly Target:**
   Required for validating the web player:
   ```bash
   rustup target add wasm32-unknown-unknown
   ```
   The `justfile` (`wasm-check`, the `web` recipes), `crates/wolf-web/build.sh` and the CI workflows build it with WebAssembly SIMD (`CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-C target-feature=+simd128"`), so the pixel loops of `wolf-render` vectorize in the browser as they do for SSE2 and NEON. The web player therefore needs a browser with WebAssembly SIMD (Chrome 91, Firefox 89, Safari 16.4 or later). A `RUSTFLAGS` variable in the environment replaces the flag.

3. **Python 3 & PyYAML:**
   Required for running the architectural boundary linter and Python CLI test suites:
   ```bash
   pip install pyyaml
   ```

4. **Git Hooks Setup:**
   Configure the repository hooks to enforce commit formatting and prevent committing raw evidence identifiers:
   ```bash
   just setup-hooks
   ```
   The `pre-commit` hook stays fast (conflict markers, file size, boundaries, complexity, `gitleaks`) and runs no cargo command. The `pre-push` hook runs `just quick` when the pushed commits change Rust code, a manifest, the justfile or a workflow, so a broken clippy or wasm32 build is refused before CI sees it. The checks read the working tree; skip them once with `git push --no-verify` or `EASYWOLF_SKIP_PRE_PUSH=1`. After the checks it runs `just target-size`, which warns (never blocks) when `target/` passes 80 GB (`EASYWOLF_TARGET_WARN_GB` changes the limit): Cargo keeps a build for every feature set, profile, target and compiler version it has compiled and never deletes one, so `target/` only grows until `just clean`.

5. **Optional Productivity Tools:**
   - [`cargo-nextest`](https://nexte.st/): Dramatically speeds up workspace test execution (`just test-fast`).
   - [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny): Checks dependency licenses, bans, and security advisories (`just deny`).
   - [`cargo-machete`](https://github.com/bnjbvr/cargo-machete): Detects unused crate dependencies (`just machete`).
   - [`uv`](https://docs.astral.sh/uv/): **Required by `just check`.** `just lint-extra` runs ruff, typos, shellcheck, actionlint and zizmor through `uvx` at pinned versions, so nothing else needs installing.
   - [`gitleaks`](https://github.com/gitleaks/gitleaks): Scans for committed secrets (`just secrets`). When installed, the pre-commit hook also scans the staged changes.
   - `cargo-fuzz`: Nightly toolchain utility for running continuous libFuzzer targets.

---

## The Quality Gate and Inner Loop

To maintain deterministic parity across platforms without regressions, EasyWolf enforces a strict two-tier verification workflow:

```mermaid
flowchart TD
    Inner["<b>Inner Loop: just quick (~2-3s)</b><br/>• Formatting (fmt-check) &nbsp; • Boundary and Complexity Linters<br/>• Clippy (warnings as errors) &nbsp; • WebAssembly Check"]
    --> Outer["<b>Outer Quality Gate: just check (~20-30s)</b><br/>1. fmt-check &nbsp; 2. lint &nbsp; 3. doc-check<br/>4. lint-boundaries &nbsp; 5. lint-complexity &nbsp; 6. lint-extra<br/>7. test-fast &nbsp; 8. test-tools &nbsp; 9. wasm-check"]
```

### Fast Inner Loop (`just quick`)
While actively editing code, run the lightweight inner loop to catch formatting issues, lint warnings, and boundary violations without waiting for full test suites:

```bash
just quick
```

### Targeted Tests (`just t`, `just test-changed`)
Between the inner loop and the full gate, run only the tests a change can affect. `just t <crate> -E 'test(<file>::)'` (or `-E 'test(<name>)'`) runs one crate, one test file or one name filter; `just test-changed` maps the git diff to crates and their reverse dependencies. Heavy recipes wait for a machine-wide slot (`tools/cargo-slot.sh`), so parallel agents or worktrees do not exhaust the CPU and memory; see [Building from Source](tutorials/building_from_source.md).

The integration tests of a crate are linked as one `tests/it` binary, and a plain `cargo test` (the CI test job, `cargo llvm-cov`) runs all of it in one process, where nextest gives each test its own. A test that installs a process-wide logger, panic hook or allocator, or reads one (`crash_context`, `steady_state_zero_alloc`, `vm_telemetry` in `wolf-core`), therefore lives in its own file beside `tests/it`, not inside it.

### Full Quality Gate (`just check`)
Before committing changes or opening a pull request, run the comprehensive quality gate:

```bash
just check
```

`just check` executes ten validation stages in sequence:
1. `fmt-check`: Verifies code formatting with `rustfmt`. Auto-format with `just fmt`.
2. `lint`: Runs `cargo clippy` across all workspace crates and targets, treating warnings as errors.
3. `lint-lib`: Runs `cargo clippy` on the library code of `wolf-core` and `wolf-parsers` alone. Their strict `deny` lints are off under the `test-support` feature, which a workspace `--all-targets` build always turns on through a dev-dependency, so `lint` cannot see them; `--lib` leaves dev-dependencies out, as the CI wasm32 and Android builds do.
4. `doc-check`: Compiles API documentation with `rustdoc`, ensuring zero broken links or missing docs.
5. `lint-boundaries`: Enforces architectural module boundaries using `tools/lint_boundaries.py`.
6. `lint-complexity`: Checks the production code of every crate with `tools/lint_complexity.py` (test code left out): a source file holds at most 1,200 production lines (neither blank nor comment-only), a function a Sonar cognitive and a McCabe cyclomatic complexity of at most 25. A flat one-arm-per-case table (an opcode dispatch, a key-code name lookup) opts out with `// lint-complexity: allow(reason = "...")` or `#[allow(clippy::cognitive_complexity, reason = "...")]`; `--top N` lists the most complex functions and `--loc` the file sizes.
7. `lint-extra`: Lints what clippy does not read, with pinned versions through `uvx`: the Python tools (`ruff`, configured in `ruff.toml`), the spelling of sources and docs (`typos`, `.typos.toml`), the shell scripts and hooks (`shellcheck`) and the GitHub workflows (`actionlint`, and `zizmor` for their security: actions pinned to a commit hash, narrow permissions).
8. `test-fast`: Runs the complete Rust unit and integration test suite (via `cargo nextest` if installed).
9. `test-tools`: Runs all the Python packaging and utility test suites in parallel.
10. `wasm-check`: Verifies compilation for the WebAssembly target (`wasm32-unknown-unknown`) and runs clippy on `wolf-core`, `wolf-host`, `wolf-host-ui` and `wolf-web` for it, the same command as the CI WebAssembly job.

### Reports that are not gates

- `just lint-strict` counts, per lint, the warnings of the stricter clippy lints (`unwrap_used`, `expect_used`, `indexing_slicing`, `arithmetic_side_effects`, `as_conversions`, complexity) and of the platform calls `wolf-core` and `wolf-parsers` must not make (`std::fs`, `Instant`, `SystemTime`, threads, `std::env`; the list is `.config/clippy-strict/clippy.toml`) in the library code of those two crates. The library code of both crates is at zero, and the lints are `deny` in the `lib.rs` of each crate (test code and the `test-support` fixtures are exempt), so `just lint-lib` (the two core crates), `just lint` (the others) and `just check` refuse a new `unwrap`, unchecked index, plain arithmetic on data, `as` cast or oversized function. A site that is sound by construction carries `#[allow(clippy::<lint>, reason = "...")]` on the smallest scope, with a reason that names the invariant (no file-level allow, no `#[expect]`); where the engine mirrors a 32-bit wrap of Game.exe, use the explicit `wrapping_*` method instead. It then counts the complexity lints (`cognitive_complexity`, `too_many_lines`, `excessive_nesting`, `large_types_passed_by_value`, `large_stack_arrays`; thresholds in `clippy.toml`: cognitive complexity 25, 100 lines, 7 arguments, 6 nested blocks, 256 bytes by value, 16 KiB arrays) in the library and binary code of the other crates, where they are `deny` too outside test code (`wolf-ui` is generated Slint code and stays outside). The report is not a gate and exits 0; it checks the platform calls and counts what the `deny` attributes would reject.
- `just secrets` scans the git history for committed secrets with `gitleaks`.
- Tests have one of three tiers (see `CONTRIBUTING.md`). **Default to Tier 1**: build the data in memory (`MemoryGameFolder`, `MemorySaves`, `WolfMap` / `WolfTileSetData` / `WolfCommonEventData` builders, `wolf_host::archive_fixtures`) or read the synthetic `crates/wolf-parsers/tests/fixtures/blank_project`; the test must pass, with its assertions running, under `EASYWOLF_FIXTURES=/nonexistent`, and never starts with a skip. Use **Tier 2** (`sample_ja`, the official WOLF RPG Editor 3.736 Japanese sample, or `sample_en`, the 3.691 English one) only when real asset volume, real Shift-JIS or UTF-8 text, fonts, audio or sample-game parity cannot be captured synthetically, and assert against what the stock sample holds (no saves or golden files: write the save through the engine and read it back). Never add a test that names a commercial or third-party title, or reads a private corpus, to this workspace: corpus-wide compatibility sweeps and checks against saves a real `Game.exe` wrote belong in a separate private corpus repository.
- `just setup-samples` (`tools/setup_samples.py`) downloads the two official archives from their pinned release URLs, checks their SHA-256 and freezes `Data/` and `Game.exe` read-only into `.targets/fixtures/sample_ja` and `sample_en` with a hash manifest, so that a game run cannot change a test result. A test reads `fixtures::path("<role>/...")` and never `.targets/<game>/...`: `python3 tools/lint_boundaries.py` (rule `fixture-path`, part of `just quick`) fails a test whose string names `.targets/`, a live game folder or alias (`tools/fixtures.toml` lists them), or the `Save/` folder of a game. When a sample changes on purpose (a new official release), update the pin in `tools/setup_samples.py`, install with `--force` and re-check the map ids, file names and tick counts the Tier 2 tests assert.
- `just test-samples` runs the workspace tests on a machine that has both samples and fails on every test that skipped for want of data (the tests print `skipped: ...` and count as passed otherwise); `tools/samples_allowed_skips.txt` lists the skips no data avoids, each with its reason. The opt-in `samples` job of `ci.yml` runs it on a self-hosted runner; pull-request CI is Tier 1 only and never downloads a sample. A machine keeps its own build limits (`EASYWOLF_SLOTS`, `EASYWOLF_JOBS`, `NEXTEST_PROFILE`, `NEXTEST_TEST_THREADS`) in the git-ignored `.config/local.env` or `~/.config/easywolf/build.env`.

### Unsafe code

The workspace denies `unsafe_code` (`[workspace.lints.rust]`); an exception is a local `#[allow(unsafe_code)]` with a `SAFETY` comment. The libraries of `wolf-parsers`, `wolf-core`, `wolf-render` and `wolf-web` have no exception and carry `#![forbid(unsafe_code)]`, which an `allow` cannot override: a parser of untrusted files never gets an `unsafe` block. (The one `allow` in `wolf-core` is the counting allocator of the `steady_state_zero_alloc` integration test, a separate crate.)

### Weekly checks

`.github/workflows/weekly.yml` runs, every Sunday and on demand, what is too slow for a push. Each has a recipe to run by hand:

- **Fuzzing** (`just fuzz-parsers <target> [seconds]`): `fuzz_map`, `fuzz_save` and `fuzz_dx_archive`, ten minutes each. The corpus is kept from one week to the next; a crashing input is uploaded as the `fuzz-crash-<target>` artifact. Needs a nightly toolchain and `cargo-fuzz`.
- **Miri** (`just miri [crate] [nextest args]`): the untrusted-input unit tests on the Miri interpreter, which reports undefined behaviour. It is 10 to 100 times slower than a test run, so each crate has a scope: `wolf-parsers` runs everything except the archive tests that decompress megabytes and the test that walks the local corpus, `wolf-core` runs its `save::` tests (the loader of untrusted save files) except `save::state_tests`, whose truncation sweeps take over ten minutes each under Miri. Pass `-j 6` to bound the memory and `-E 'test(~name)'` to narrow a run. Needs nightly with the `miri` component, and `cargo-nextest`.
- **Coverage floor** (`just coverage-gate`): line coverage of `wolf-parsers` and `wolf-core`, test code excluded, must not fall under the floor written in the recipe. Raise the floor when coverage rises; lower it only for a stated reason in the commit. The lcov report is the `coverage-lcov` artifact.

### Mutation testing (`wolf-core`)

Coverage says a line ran, not that a test would notice if it were wrong. [cargo-mutants](https://mutants.rs) changes the code of `wolf-core` one small way at a time (`+` into `-`, `<` into `<=`, a function body replaced by a default value) and runs the tests: a mutant that no test fails on is **missed**, a line to check with a stronger assertion. Settings are in `.config/mutants.toml`; the package is always `wolf-core`.

```bash
cargo install cargo-mutants --locked

# What would be mutated (no test runs): about 8,600 mutants
just mutants-list

# One file, the way to close a gap (each mutant rebuilds the tests: about a minute)
just mutants --file crates/wolf-core/src/interpreter/opcodes_control.rs

# Only the code the current change touched
git diff master -- crates/wolf-core > /tmp/wolf-core.diff
just mutants --in-diff /tmp/wolf-core.diff
```

The report is `target/mutants/mutants.out/`: `missed.txt` lists what to fix, `caught.txt` and `timeout.txt` what the tests already catch. Never run the whole crate on a development machine; the workflow `.github/workflows/mutants.yml` does it, in parallel slices, when started from the Actions tab (it has no schedule: a full run is about 8,400 runner-minutes, several times what a GitHub Pro account includes per month) (`just mutants-shard K/N`, K counted from 0, reproduces one). It reports, it does not gate: the score is read from the job summary, and a missed mutant is fixed by a test that fails on the mutated behavior. Only a mutant proven equivalent (no test can tell it from the original, such as a value nothing reads) goes into `exclude_re` in `.config/mutants.toml`, one entry per mutant with the reason in a comment, never a pattern broad enough to hide a real gap.

---

## Architectural Boundary Enforcement

EasyWolf maintains a strict separation of concerns to ensure the engine remains fully cross-platform and modular:

```bash
# Check architectural boundaries standalone
just lint-boundaries

# List all architectural boundary rules
python3 tools/lint_boundaries.py --list
```

### Core Invariants:
1. **Frontend Isolation:** Platform frontends (`wolf-desktop`, `wolf-android`, `wolf-web`) must never contain gameplay, VM opcode, or physics logic. All simulation rules belong in `wolf-core`.
2. **Stateless Parsers:** Format parsers (`wolf-parsers`) must remain stateless and decoupled from the runtime game state.
3. **Clean-Room Boundary:** Crate source code in `crates/*` must never cite disassembly addresses, proprietary decompiler names, or raw evidence identifiers.
4. **Platform Agnosticism:** Core simulation crates (`wolf-parsers`, `wolf-core`, `wolf-render`) must compile cleanly without native OS API dependencies.

---

## Contributor Tracks

Depending on the feature or subsystem you are contributing to, consult the specialized guides:

### Track A: Event VM & Gameplay Opcodes
If you are implementing new event commands, debugging variable math discrepancies, or fixing event script execution:
- See **[Implementing VM Opcodes](guides/contrib_opcodes.md)** for:
  - Registering opcode constants in `crates/wolf-core/src/interpreter/mod.rs`.
  - Hooking into the opcode dispatch table.
  - Writing deterministic headless unit tests with `EventInterpreter`.
  - Saturating arithmetic rules (±2,000,000,000) and division-by-zero invariants.

### Track B: Game Compatibility & Golden Audits
If you are testing real commercial or fan WOLF RPG titles, validating save data, or auditing visual rendering fidelity:
- See **[Regression Audits & Visual Golden Comparison](guides/contrib_regression.md)** for:
  - Running parallel corpus stress-tests (`just audit-corpus`, on a machine that has a local game corpus).
  - Headless map sweeping (`just sweep-maps`) and bot exploration (`just explore`).
  - Comparing frame buffers against pixel-perfect reference goldens (`golden_compare`).
  - Verifying the 4 scene invariants (0 skipped opcodes, 0 missing assets, 0 unexpanded text codes, 0 line wraps).

### Track C: Binary Fuzzing & Telemetry
If you are hardening format parsers against corrupt inputs, diagnosing performance bottlenecks, or inspecting runtime state:
- See **[Fuzz Targets, Diagnostics & Logging](guides/contrib_fuzzing.md)** for:
  - Running continuous libFuzzer suites on maps, saves, and DXArchives (`just fuzz-smoke`).
  - Fuzzing game data and common event boundaries (`just fuzz`, `just fuzz-ce`).
  - Configuring execution trace filters with `EASYWOLF_LOG=vm,var,xfer`.
  - Using the in-game diagnostics HUD (<kbd>F1</kbd>, <kbd>F3</kbd>, <kbd>F7</kbd>, <kbd>F8</kbd>, <kbd>F9</kbd>).

---

## Pull Requests and Commit Conventions

To maintain a clean and automated commit history, adhere to the following standards:

1. **Conventional Commits:**
   Format commit messages using the Conventional Commits specification:
   ```text
   type(scope): brief description in imperative mood

   Detailed explanation of what changed and why, referencing any issue numbers.
   ```
   Common types include: `feat`, `fix`, `docs`, `refactor`, `test`, `perf`, `chore`.

2. **Green Quality Gate:**
   Ensure both `just check` and `just test-tools` pass with exit code 0 before submitting a pull request.
