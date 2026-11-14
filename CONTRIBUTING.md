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
  skip when a local game is absent.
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
and why in the body.

`just check` also runs `just lint-boundaries` (no gameplay logic in a front end,
no disassembly addresses anywhere) and `just lint-extra` (ruff on the Python
tools, typos, shellcheck, actionlint and zizmor on the workflows; they run
through `uvx`, so [uv](https://docs.astral.sh/uv/) is the only thing to install).
`just deny` checks the dependency licenses and advisories against `deny.toml`
(`cargo install cargo-deny --locked`). The stricter clippy lints (no `unwrap`, unchecked
index, plain arithmetic on data or `as` cast) are `deny` in the library code of `wolf-core`
and `wolf-parsers`; a site that is sound by construction takes a local
`#[allow(clippy::<lint>, reason = "...")]`. `just lint-strict` reports them, plus the
platform calls the two crates must not make. `just secrets` scans the history with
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
The tests that need the reference games read frozen, read-only copies of them in
`.targets/fixtures/` (`python3 tools/freeze_fixtures.py` makes them, `tools/lint_boundaries.py`
refuses a test that reads a game folder or its `Save/` directly) and skip (and count as passed)
where a fixture is missing; `just test-corpus` runs the workspace tests with the games and fails on every skip
`tools/corpus_allowed_skips.txt` does not allow, and the `corpus` runner runs it. A machine
keeps its own build limits in the git-ignored `.config/local.env` (see
`docs/public/tutorials/building_from_source.md`).
The corpus audit (`just audit-corpus`) needs the reference
games, which are not in this repository: it runs only when the repository
variable `AUDIT_CORPUS` is `true` and a self-hosted runner labelled `corpus`
has them (`$EASYWOLF_CORPUS`, default `~/.targets`).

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
