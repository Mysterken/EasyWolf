# wolf-web

The browser front end, compiled to `wasm32-unknown-unknown`: the engine drawn on a canvas, audio
through Web Audio and games opened from a folder or archive the player picks.

## Layout

- `lib`, `platform`: the entry point and the platform wiring.
- `canvas`, `presenter`, `overlay`: drawing.
- `audio`, `speech`: Web Audio output and speech.
- `input`, `listeners`: keyboard, pointer and touch.
- `folder`, `sideload`, `streaming`, `preferences`: games and settings in the browser.
- `clock`, `logger`.

## Building

`just wasm-check` type-checks the crate for the browser target. `build.sh` builds the page;
serve its output with any static HTTP server.

## Notes

`wolf-host` is used without its native features, so no `winit`, `rodio` or `rustysynth` reaches
the wasm build.
