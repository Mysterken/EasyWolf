# wolf-host

The platform abstraction layer. It joins the parsers, the VM and the renderer into a running
engine (`EngineHost`) and holds everything the front ends share, behind traits where the
platform differs.

## Layout

- `engine/` is the host loop: `mod.rs` (the `EngineHost` and its tick), `gameplay`, `touch`,
  `hotkeys`, `save_manager`, `sprites`, `render`, `diagnostics`, `mem_report`.
- Files and games: `files`, `file_source`, `game_source`, `containers`, `sideload`, `import`,
  `patches`, `saves`, `zip_*`, and the archive readers `sevenz_source` and `rar_source`.
- Presentation helpers: `scaler/` (integer and fractional scaling, filters, softbuffer
  conversion), `pointer`, `touch_map`, `text_entry`, `winit_keys`, the `slint_*` interface.
- Settings: `settings`, `preferences` (the shared settings store), `log_filter`
  (the `EASYWOLF_LOG` / `RUST_LOG` filter).
- Audio: `audio_volume`, `audio_length`, `block_ring` (the lock-free block queue behind
  background MIDI synthesis), `reopen` (the output reopen supervisor) and `native_audio/`
  (`sources`, `midi`, `library`: decoding, the SoundFont loader and the sound cache shared by
  the desktop and Android front ends).

## Features

| Feature | Effect |
| --- | --- |
| `archive-zip` | ZIP games (always built in) |
| `archive-7z`, `archive-rar` | the `.7z` and `.rar` readers; on by default |
| `bundled-sample` | marks a build that bundles the sample game |
| `winit-keys` | `winit_keys`, for the winit front ends |
| `native-audio` | `native_audio` (`rodio`, `rustysynth`) |
| `test-support` | archive builders for tests |
| `mem-stats` | byte accounting |

A standalone game package builds with `--no-default-features --features archive-zip`, which
leaves the 7z and RAR readers and their dependencies out of the binary.

The crate compiles for `wasm32-unknown-unknown` without the native features.

## Tests

`cargo test -p wolf-host`; with `--features native-audio` for the audio modules.
