# EasyWolf Repository Instructions

EasyWolf is a clean-room Rust implementation of the WOLF RPG Editor game player targeting Desktop (`wolf-desktop`), Web/WASM (`wolf-web`), and Android (`wolf-android`).

## Workspace Architecture & Crate Boundaries

Follow the strict layered pipeline; never leak platform/OS APIs into lower crates (`python3 tools/lint_boundaries.py` enforces these rules):

1. `crates/wolf-parsers`: Stateless binary format readers (`.dat`, `.mps`, `.project`, `.sav`, archives). Uses `#![forbid(unsafe_code)]` and strict clippy lints (`unwrap`, unchecked indexing, plain arithmetic on untrusted data, and `as` casts are denied).
2. `crates/wolf-core`: Platform-agnostic 60 UPS event VM, game state, pathfinding, and collision logic. Uses `#![forbid(unsafe_code)]` and strict clippy lints.
3. `crates/wolf-render`: CPU software (`softbuffer`) and WGPU hardware (`gpu` feature) 2D tilemap, sprite, typography, and picture rasterizer outputting into a platform-agnostic frame pipeline. Uses `#![forbid(unsafe_code)]`.
4. `crates/wolf-video`: Pure-Rust video decoders (Ogg Theora, H.264 MP4, AVI) and their 60 Hz player; uses no OS API.
5. `crates/wolf-host`: Platform abstraction layer (VFS, audio, pacing, settings, video playback, custom controls).
6. `crates/wolf-ui`: Compiled `.slint` UI components (launcher, settings, touch layout editor, developer HUD), kept separate to isolate generated code and build RAM.
7. `crates/wolf-host-ui`: Slint UI host bridges decoupling `slint` from headless `wolf-host` and `wolf-tools`.
8. `crates/wolf-packer`: Pure-Rust zero-toolchain game repacker targeting released EasyWolf runtimes.
9. `crates/wolf-native`: What the desktop and Android front ends share: the sound player.
10. `crates/wolf-text`: The text of the menus (`lang/*.toml`) and the generator of the Slint global `wolf-ui` reads it from; `.slint` files hold no words of their own.
11. Frontends & Tooling: `crates/wolf-desktop`, `crates/wolf-web`, `crates/wolf-android` (no gameplay logic in frontends), plus `crates/wolf-tools` (headless QA audits, fuzzers, golden comparison, typography inspection).

## Documentation & Safety Invariants

- `#![deny(missing_docs)]` is enforced on all workspace crates except `wolf-ui` (generated Slint code). Document every new `pub` item with clean-room terminology and proper backticks (`clippy::doc_markdown`).
- Keep code comments and docstrings clean-room (`just lint-boundaries`): no internal specs, milestones/waves, x86 binary internals, `.targets/` paths, or workflow jargon (on-disk file format byte layouts remain allowed).
- Never introduce `unsafe` code without an explicit justification where allowed; core crates forbid `unsafe`.
- Keep public documentation synchronized with code changes (`docs/public/`, `crates/*/README.md`).

## Contributor Policy (`CONTRIBUTING.md`)

- **Player-only scope:** Describe EasyWolf as playing/reading games made with WOLF RPG Editor (never include tools, CLI flags, or public wording about pulling files out of or bypassing protection on game packages).
- **No game assets or keys:** Never commit proprietary game files, artwork, audio, saves, or game-specific keys. Tests must build synthetic fixtures in memory or skip cleanly when local fixtures are absent (`EASYWOLF_FIXTURES=/nonexistent`).

## Verification & Commits

- Use `tools/cargo-slot.sh` (or `just` recipes, which already wrap Cargo invocations) to avoid parallel OOMs.
- Before finishing any change, run:
  ```sh
  EASYWOLF_FIXTURES=/nonexistent just check
  ```
  This runs `cargo fmt --check`, strict `clippy`, `RUSTDOCFLAGS="-D warnings" cargo doc`, `lint_boundaries.py`, `lint_complexity.py`, `lint_public_docs.py`, `lint-extra` (`ruff`, `typos`, `shellcheck`, `actionlint`, `zizmor`), workspace tests, every Python tool test suite, and `wasm32-unknown-unknown` checks.
- For documentation updates, also verify `python3 tools/build_docs.py --fast` and `just qa-docs`.
- Write commit messages using Conventional Commits (for example, `fix(core): handle empty choice branch`).
- Say what the engine does and why. Code, comments, tests, documents and commit messages carry no analysis notes about the original program, no program addresses, no private paths or names, and no AI attribution lines.
- Name a real game only when strictly necessary; for behaviour that is not about one game, describe it ("a v2.x Wolf game"). Benchmark pages and their data keep their names.
- The git hooks check commits and pushes. Never skip them; fix what they report.
- A change in behaviour comes with a test and with its public documentation.
