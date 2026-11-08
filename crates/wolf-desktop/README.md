# wolf-desktop

The Windows, Linux and macOS front end: a `winit` window presented through `wgpu`, with a
`softbuffer` fallback.

## Layout

- `main`, `launch`, `options`: the command line and start-up.
- `app`: the window, input and frame loop. `input_map`, `pointer_map`, `settings_keys`: input.
- `wgpu_presenter`, `overlay_pass`, `display.wgsl`, `overlay.wgsl`: the GPU presentation.
- `audio`, `midi`: output through `rodio` and `cpal`; decoding, the sound cache and MIDI come
  from `wolf_host::native_audio`.
- `logger`, `pacing_log`, `pacing_session`, `tick_source`, `timer`: logging and timing.

## Running

```
cargo run -p wolf-desktop --release -- <path to a game folder>
```

## Features

`archive-7z` and `archive-rar` (default) are passed to `wolf-host`; build with
`--no-default-features` for a ZIP-only package. `bundled-sample` passes the marker through.

## Tests

`cargo test -p wolf-desktop`.
