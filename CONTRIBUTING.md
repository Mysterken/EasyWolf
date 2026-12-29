# Contributing to EasyWolf

Thank you for helping. EasyWolf is a player for games made with WOLF RPG
Editor, and a few rules keep it that way.

## What we do not accept

These are refused in issues and pull requests alike, whatever the reason:

- **Tools that write out a game's contents.** No command, example, option,
  script or public function that lists a game package and saves what is in it.
  Reading a file by its path while the game runs is how the player works.
- **Support for the editor's Pro protection.** No reading of protected data, no
  work towards it, no add-ons that do it, no discussion of how that protection
  works.
- **Keys that belong to one game or one creator.** Not in code, tests, issues
  or commit messages. A player supplies a key for their own game at run time.
- **Game data.** No game files, artwork, audio, saves or screenshots of games
  in the repository. Tests use synthetic files built by the test itself, or
  skip when a local game is absent. (A bug report is not the repository: the
  bug template asks for the save and the log, and the developer panel's
  **Report** block, so the bug can be reproduced.)
- **Code taken from the original player.** Nothing copied or translated from its
  program, by hand or with a tool. Describe what it does in your own words, and
  write the code from that.
- **Wording that describes the player as something else.** Say "plays",
  "reads games packaged by the editor".

## What helps

- Reports of games that do not play, with the game's name and version, what
  you did, and what you expected.
- Fixes and tests for the player's behaviour, matching the original player.
- Support for new platforms, kept out of the platform-neutral crates
  (`wolf-parsers`, `wolf-core`).

## Working on the code

```sh
just android-check  # the CI Android job; needs an NDK under ANDROID_HOME
just check      # formatting, strict clippy, unit and tool tests, wasm build
```

Everything must pass with no warnings before a pull request is opened.
The Rust version is named in [`rust-toolchain.toml`](rust-toolchain.toml); to
raise it, change it there, then run `python3 tools/lint_toolchain.py`, which lists
every other place that has to follow.
Commits follow Conventional Commits (`feat(host): …`). Describe what changed
and why in the body when the change is not self-explanatory; run
`just setup-commit-template` to enable [`.gitmessage`](.gitmessage).

`just check` also runs `just lint-boundaries` (no gameplay logic in a front end,
strict clean-room source boundaries), `just lint-complexity` (no source file over 1,200
production lines, no function over a cognitive or cyclomatic complexity of 25; a flat
one-arm-per-case table opts out with `// lint-complexity: allow(reason = "...")`) and
`just lint-extra` (ruff on the Python
tools, typos, shellcheck, actionlint and zizmor on the workflows; they run
through `uvx`, so [uv](https://docs.astral.sh/uv/) is the only thing to install).
`just check` leaves out the Android job: `just android-check` runs it, and the pre-push
hook does when a push changes `wolf-android` or a crate it uses and an NDK is found.
`just deny` checks the dependency licenses and advisories against `deny.toml`
(`cargo install cargo-deny --locked`). The stricter clippy lints (no `unwrap`, unchecked
index, plain arithmetic on data or `as` cast) are `deny` in the library code of `wolf-core`
and `wolf-parsers`; a site that is sound by construction takes a local
`#[allow(clippy::<lint>, reason = "...")]`. Every crate denies the complexity lints
(`cognitive_complexity`, `too_many_lines`, `excessive_nesting`, `large_types_passed_by_value`,
`large_stack_arrays`; thresholds in `clippy.toml`) outside its test code. `just lint-strict`
reports them all, plus the platform calls the two core crates must not make. `just secrets` scans the history with
[gitleaks](https://github.com/gitleaks/gitleaks).

### Continuous integration

`.github/workflows/ci.yml` runs the same gates on every push to `master` and
every pull request: formatting and clippy, the tests on Linux, Windows and macOS, the `wasm32` and Android builds, the boundary lint with the tool tests,
`just lint-extra`, and `cargo deny`. `.github/workflows/security.yml` repeats
`cargo deny` every week (a new advisory does not wait for a push), scans the
whole git history with gitleaks and checks the workflows with zizmor; the
workflow actions are pinned to a commit hash, which Dependabot keeps current.
Updates made by hand (`cargo update`, a new action pin) follow Dependabot's cooldown: take only releases at least 7 days old, unless a security fix or a fault you need fixed says otherwise.
`.github/workflows/weekly.yml` runs, once a week, the libFuzzer targets of `fuzz/`, the unit
untrusted-input tests of `wolf-parsers` and `wolf-core` under Miri, and a line-coverage floor
for the same two crates (`just fuzz-parsers`, `just miri`, `just coverage-gate`).
`.github/workflows/mutants.yml` runs mutation testing of `wolf-core` (cargo-mutants) when started by hand
(a full run is about 140 machine hours, so it has no schedule) and reports the mutants no test catches (`just mutants`, `just mutants-shard`).
`.github/workflows/release.yml` builds a `v*` tag into a draft release. The files are those of
`.github/release-files.txt`, and the APK is signed with the key of the `release` environment.
To try the builds, run the workflow by hand on a branch: it publishes nothing.

To release a new version:

1. Change the one line: `version` under `[workspace.package]` in the root `Cargo.toml`. Every
   crate reads it, so the app's About section, the Android `versionName` and `versionCode` and the
   packager image follow. Run `cargo check` so that `Cargo.lock` records it (and
   `cargo metadata --manifest-path fuzz/Cargo.toml` for `fuzz/Cargo.lock`), and commit.
2. Tag that commit `v` and the version (`git tag v0.3.0`) and push the tag.

The release stops before building anything when the tag and the version differ
(`python3 tools/check_release.py version v0.3.0` says the same on your machine). A pre-release tag
such as `v0.3.0-rc1` is a candidate of 0.3.0 and needs no other version. `crates/wolf-plugin`
keeps its own number. Android accepts an update only with a higher `versionCode`, so a version
never goes down, and no part of it may pass 255.
A machine keeps its own build limits in the git-ignored `.config/local.env` (see
`docs/public/tutorials/building_from_source.md`).

### Test tiers

The repository's automated tests form two public tiers:

| Tier | What it reads | How to run it | Skips |
| :--- | :--- | :--- | :--- |
| 1. Game-agnostic | Data built in memory and synthetic projects under `crates/wolf-parsers/tests/fixtures/` (written by `tools/build_fixtures.py`) | `just check` (and every pull request) | None; passes with `EASYWOLF_FIXTURES=/nonexistent` |
| 2. Official samples | The official sample games (WOLF RPG Editor 3.736 Japanese, 3.691 English and 2.24 Japanese), frozen read-only locally | `just setup-samples && just test-samples` | None once installed; without them these tests skip under `just check`, which says so when it ends |

`just check` is Tier 1 and runs out of the box on a clean checkout: it reads no game and downloads nothing. `just setup-samples` downloads each official sample archive once from its pinned release URL (the JA 3.736 and 2.24 zips from silversecond.com and the EN 3.691 zip from the WOLF RPG Editor Translation Gallery), checks it against the SHA-256 pinned in `tools/setup_samples.py`, and freezes `Data/` and `Game.exe` read-only with a hash manifest (`--ja-zip PATH` / `--en-zip PATH` use local archives instead). The only other thing that downloads them is the `Sample-game tests` CI job ([`samples.yml`](.github/workflows/samples.yml)), which fetches them from the same URLs and keeps only an encrypted copy of the archives in the Actions cache for its own later runs. `cargo build`, `cargo test`, and `build.rs` never touch the network, and no sample byte is committed (see [`LEGAL.md`](LEGAL.md)). `just test-samples` runs the workspace and fails on any `skipped:` line not listed in `tools/samples_allowed_skips.txt`. Tests read sample data only through `fixtures::path("sample_ja/Data")` so `tools/lint_boundaries.py` can guarantee isolation from live game folders.

Never add a test that names a commercial or third-party title or depends on local private game files.

For public documentation changes, run `just lint-docs` and `python3 tools/build_docs.py --fast` alongside `just doc-check`.

### Packaging with Docker

The default stage of the `Dockerfile` is the published packager, which
packages a game without Rust or Python on the host:

```sh
docker build -t easywolf-pack .
docker run --rm -v "$(pwd)":/game easywolf-pack --target web --output dist/
```

`--target` is `web`, `linux` or `android`; `--output` is relative to the
mounted game folder. `docker build --target dev .` makes the build and test
environment instead. That one holds the Android SDK and NDK: keep it local.
The published stage must not be built from it, which `tools/check_image.py`
checks.

### File formats

`docs/public/schemas/` holds Kaitai Struct schemas of the formats the engine
reads (see its README). `tools/test_ksy_schemas.py` checks them.

## Reporting a problem with a game

Use the issue templates. Never attach game files; name the game and its
version instead.
