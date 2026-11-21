# Contributing to EasyWolf

Thank you for helping. EasyWolf is a player for games made with WOLF RPG
Editor, and a few rules keep it that way.

## What we do not accept

These are refused in issues and pull requests alike, whatever the reason:

- **Tools that write out a game's contents.** No command, example, option,
  script or public function that lists a game package and saves what is in it.
  Reading a file by its path while the game runs is how the player works.
- **Support for the editor's Pro protection.** No reading of protected data, no
  work towards it, no discussion of how that protection works.
- **Keys that belong to one game or one creator.** Not in code, tests, issues
  or commit messages. A player supplies a key for their own game at run time.
- **Game data.** No game files, artwork, audio, saves or screenshots of games
  in the repository. Tests use synthetic files built by the test itself, or
  skip when a local game is absent. (A bug report is not the repository: the
  bug template asks for the save and the log, and the developer panel's
  **Report** block, so the bug can be reproduced.)
- **Wording that describes the player as something else.** Say "plays",
  "reads games packaged by the editor".

## What helps

- Reports of games that do not play, with the game's name and version, what
  you did, and what you expected.
- Fixes and tests for the player's behaviour, matching the original player.
- Support for new platforms, kept out of the platform-neutral crates
  (`wolf-parsers`, `wolf-core`).
- Extra container formats, added through `ContainerProvider` and
  `ContainerRegistry` in `wolf-host`. The project does not host or accept
  providers for protected data.

## Working on the code

```sh
just check      # formatting, strict clippy, unit and tool tests, wasm build
```

Everything must pass with no warnings before a pull request is opened.
Commits follow Conventional Commits (`feat(host): …`). Describe what changed
and why in the body when the change is not self-explanatory; run
`just setup-commit-template` to enable [`.gitmessage`](.gitmessage).

`just check` also runs `just lint-boundaries` (no gameplay logic in a front end,
no disassembly addresses anywhere), `just lint-complexity` (no source file over 1,200
production lines, no function over a cognitive or cyclomatic complexity of 25; a flat
one-arm-per-case table opts out with `// lint-complexity: allow(reason = "...")`) and
`just lint-extra` (ruff on the Python
tools, typos, shellcheck, actionlint and zizmor on the workflows; they run
through `uvx`, so [uv](https://docs.astral.sh/uv/) is the only thing to install).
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
every pull request: formatting and clippy, the tests on Linux, the `wasm32` and Android builds, the boundary lint with the tool tests,
`just lint-extra`, and `cargo deny`. `.github/workflows/security.yml` repeats
`cargo deny` every week (a new advisory does not wait for a push), scans the
whole git history with gitleaks and checks the workflows with zizmor; the
workflow actions are pinned to a commit hash, which Dependabot keeps current.
`.github/workflows/cross-platform.yml` runs the tests on Windows and macOS once a week (those
runner minutes cost 2 and 10 times the Linux ones). `.github/workflows/weekly.yml` runs, once a week, the libFuzzer targets of `fuzz/`, the unit
untrusted-input tests of `wolf-parsers` and `wolf-core` under Miri, and a line-coverage floor
for the same two crates (`just fuzz-parsers`, `just miri`, `just coverage-gate`).
`.github/workflows/mutants.yml` runs mutation testing of `wolf-core` (cargo-mutants) when started by hand
(a full run is about 8,400 runner-minutes, so it has no schedule) and reports the mutants no test catches (`just mutants`, `just mutants-shard`).
A machine keeps its own build limits in the git-ignored `.config/local.env` (see
`docs/public/tutorials/building_from_source.md`).

### The three test tiers

The tests form a pyramid, and the tier of a test decides what data it may read:

| Tier | What it reads | How to run it | Skips |
| :--- | :--- | :--- | :--- |
| 1. Game-agnostic | Data the test builds in memory, and the synthetic projects under `crates/wolf-parsers/tests/fixtures/` | `just check` (and every pull request) | none; it passes with `EASYWOLF_FIXTURES=/nonexistent` |
| 2. Official samples | The two official sample games, frozen read-only in `.targets/fixtures/sample_ja` (WOLF RPG Editor 3.736, Japanese) and `sample_en` (3.691, English) | `just setup-samples && just test-samples` | none once the samples are installed; without them these tests skip and count as passed under `just check` |
| 3. Private corpus | Commercial and community games, the editor's encryption packs, saves a real `Game.exe` wrote | `just test-corpus-suite`, from the private `the private notes` repository | none; a missing fixture fails |

`just check` is Tier 1 and runs out of the box on a clean checkout: it reads no game and downloads
nothing. `just setup-samples` downloads each official archive once from its pinned release URL (the
JA 3.736 zip from silversecond.com, the EN 3.691 zip from the WoditorTranslationGallery release),
checks it against the SHA-256 pinned in `tools/setup_samples.py`, and freezes the sample's `Data/`
and `Game.exe` read-only under `.targets/fixtures/` with a hash manifest (`--ja-zip PATH` /
`--en-zip PATH` use an archive you fetched by hand). Nothing else downloads them: `cargo build`,
`cargo test` and `build.rs` never touch the network, and no sample byte is committed
(see [`LEGAL.md`](LEGAL.md)). `just test-samples` then runs the whole workspace with every skip
line printed and fails on any `skipped:` that `tools/samples_allowed_skips.txt` does not allow.
`tools/lint_boundaries.py` refuses a test that reads `.targets/` or a game's `Save/` directly: a
test names a fixture role, `fixtures::path("sample_ja/Data")`.

Tier 3 is for what the public repository must not hold: sweeps over commercial games and the
corpus, closed-editor encryption packs, real commercial `.wolf` archives, and byte comparisons with
saves a real `Game.exe` wrote. It lives in the private sibling repository (`corpus-tests/`) so the
public workspace stays free of game data and game titles.

The self-hosted runner jobs are opt-in: the corpus audit (`just audit-corpus`) runs when the
repository variable `AUDIT_CORPUS` is `true`, and the Tier 2 `samples` job when `RUN_SAMPLE_TESTS` is
`true`, each on a runner labelled `corpus` (`$EASYWOLF_CORPUS`, default `~/.targets`).

### Packaging with Docker

The `Dockerfile` has two stages. The default packages a game without Rust,
Python or an SDK on the host:

```sh
docker build -t easywolf-pack .
docker run --rm -v "$(pwd)":/game easywolf-pack --target web --output dist/
```

`--target` is `web`, `linux` or `android`; `--output` is relative to the
mounted game folder. `docker build --target dev .` makes the build and test
environment instead.

### File formats

`docs/public/schemas/` holds Kaitai Struct schemas of the formats the engine
reads (see its README). `tools/test_ksy_schemas.py` checks them.

## Reporting a problem with a game

Use the issue templates. Never attach game files; name the game and its
version instead.
