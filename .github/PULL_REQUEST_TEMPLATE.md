## What this changes

<!-- One or two sentences: what and why. -->

## Clean-room checklist

- [ ] **No disassembly copy-paste.** Nothing here is transliterated from decompiler output, and no
      disassembly address, function name or pseudo-code is in the code, comments, tests or docs.
- [ ] Behaviour that was not obvious is written down in a specification first, not guessed.
- [ ] No game data, artwork, audio, keys or save files from a copyrighted game are added.

## Checks

- [ ] `cargo test --workspace` is green.
- [ ] `cargo fmt --all -- --check` is clean.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` has no warnings.
- [ ] `just wasm-check` passes (core, host and web still build for `wasm32`).
- [ ] `python3 tools/lint_boundaries.py` is clean (no gameplay logic in a front end).
- [ ] `python3 tools/lint_complexity.py` is clean (no source file over 1,200 production lines, no function over a cognitive or cyclomatic complexity of 25).
- [ ] The commit headers are Conventional Commits (`type(scope): subject`).

## Tests

<!-- What tests were added or changed, or why none were needed. -->
