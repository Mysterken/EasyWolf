# wolf-core

The platform-agnostic game: the event virtual machine, the game state and the maths around them.
No window, no audio device and no file path appears here; those arrive through traits that the
host implements.

## Layout

- `interpreter/` runs event commands. `mod.rs` holds the dispatcher and shared state; the opcodes
  live beside it by area: `opcodes_control` (flow, waits, common events), `opcodes_variable`,
  `opcodes_database`, `opcodes_picture`, `opcodes_audio`, `opcodes_display` and `opcodes_world`
  (map and character commands). `scope` is the variable-scope helper.
- State: `variables`, `party`, `player`, `actor`, `event`, `save`, `play_time`, `random`.
- World and motion: `collision`, `find_path`, `character_path`, `follower`, `contact`, `map_edit`.
- Presentation state (no drawing): `picture`, `picture_effect`, `screen`, `transition`, `fog`,
  `panorama`, `message`, `text_codes`.
- Audio state: `audio` (the `AudioEngine` trait and mixer fades) and `audio_loop`.

## Conventions

- Arithmetic that overflows in the original 32-bit program wraps or saturates on purpose.
- Every opcode argument, variable index and map coordinate is bounds-checked.
- Behaviour comes from the clean-room specification, not from guesses.

## Tests

`cargo test -p wolf-core`. The interpreter tests are in `interpreter/tests.rs`.
