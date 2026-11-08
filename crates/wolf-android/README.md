# wolf-android

The Android front end: a `NativeActivity` app drawing through `wgpu`, with low-latency audio
through AAudio and `rodio`.

## Layout

- `lib`, `app`: the activity entry (`android_main`), the app state machine and the launcher.
- `gpu`, `gpu_layout`, `presenter`, `*.wgsl`: GPU presentation.
- `audio`, `midi`, `aaudio_raw`, `out_stream`, `reopen`, `soundfonts`: sound. Decoding, the cache
  and MIDI synthesis come from `wolf_host::native_audio`; the AAudio stream and its reopening on
  device changes are here.
- `library`, `importer`, `saves_jobs`, `files`, `picker`, `jni_picker`, `all_files`: games on
  the device and the Android file APIs.
- `input`, `hardware_keys`, `haptics`, `system_ui`, `location`, `memory`, `logger`.

## Features

| Feature | Effect |
| --- | --- |
| `entry` (default) | the `android_main` entry point |
| `archive-7z`, `archive-rar` (default) | passed to `wolf-host` |
| `bundled-sample` | passed to `wolf-host` |

## Building

```
cargo apk build -p wolf-android --release
cargo clippy -p wolf-android --target aarch64-linux-android --all-targets -- -D warnings
```

The second command needs the Android NDK environment.

## Tests

`cargo test -p wolf-android` runs on the host.
