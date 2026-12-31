# wolf-android

[![Docs](https://img.shields.io/badge/docs-quickstart--android-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_android/)
[![Download APK](https://img.shields.io/badge/download-Android%20APK-3DDC84.svg?logo=android&logoColor=white)](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk)

> **Native Android runtime with console game library shelf, AAudio synthesis, and virtual touch controls.**

`wolf-android` is the native Android frontend for EasyWolf (`[lib] name = "main"`, compiled into `libmain.so` for Android's `NativeActivity`). Built with `cargo-apk` and `tools/package_apk.py`, it supports phones, tablets, foldables, and dedicated Android handhelds (e.g., AYN Odin, Retroid Pocket).

---

## APK Flavours & Package IDs

| Flavour | Package ID | Storage Mode | Command |
| :--- | :--- | :--- | :--- |
| **Storage Release (`easywolf-android.apk`)** | `com.easywolf.engine` | All-files-access (`MANAGE_EXTERNAL_STORAGE`, feature `all-files`) | `just apk-storage` |
| **Restricted Launcher** | `com.easywolf.engine.restricted` | System document picker (`VIBRATE` only) | `python3 tools/package_apk.py --blank` |
| **Standalone Bundled Game** | `com.easywolf.game.<slug>` | Sandboxed per-game bundle with imported icon/title | `just apk path/to/game/Data` |

## Key Features

* **Console Shelf Launcher:** Organizes imported games into cards with imported icons, play time tracking, background system-font pre-warming (`wolf_host::warm_system_fonts`), non-blocking background game startup (`StartJob`), and patch management. The shelf opens from the list kept from the last time and checks it in the background, so it appears as fast with many games as with few.

* **Customizable Virtual Touch Controls & Live Layout Editor:** Supports a round direction pad with 4 or 8 directions, a 4-way cross, floating analog joystick, or drag-to-walk navigation with haptic vibration. Includes an in-game paused-frame **Touch Layout Editor** with separate Portrait/Landscape layouts, Hold/Toggle buttons, four built-in presets and named user presets, and per-game `controls.toml` persistence.

* **Hardware Gamepad Support & Remapping:** Plug-and-play support for USB-C and Bluetooth controllers (Xbox, DualSense, Switch Pro, GameSir, and handheld built-ins with `ABS_HAT0X/Y` D-pad support) plus interactive per-game button remapping with Hold/Toggle latching.

* **Low-Latency AAudio & Vulkan WGPU:** Direct hardware presentation via Vulkan (`wgpu`) with softbuffer fallback, paired with Android AAudio synthesis. On the GPU path frames are drawn by the hardware scene rasterizer and copied into the frame texture in VRAM; the softbuffer path draws them with the CPU rasterizer.

* **Home Screen Shortcuts:** A game's menu pins an icon that starts it directly, with nothing of the library drawn on the way (`src/shortcuts.rs`, `src/app/shortcuts.rs`, `java/`). The shortcut carries only the library's name of the game; an intent that names no game of the library opens nothing.

* **Save Anywhere & Message History:** From the Quick Actions strip, the Settings window or a controller (right stick press / `Select`), over a frozen game; Back closes them.

* **Saves a Game Came With:** Offered for import before the game first starts, when EasyWolf has none for it.

* **SAF Picker, All-Files Storage & `keys.toml`:** Imports `.zip` archives or folders and reads optional `keys.toml` / `game-passphrase.txt` from app storage.

## Architecture & Subsystems

| Module | Responsibility |
| :--- | :--- |
| [`lib.rs`](src/lib.rs), [`app/`](src/app/) | `NativeActivity` entry (`run`), lifecycle callbacks, launcher/game loop |
| [`launcher_scene.rs`](src/launcher_scene.rs) | Console game shelf scene, game cards, settings overlay |
| [`gpu.rs`](src/gpu.rs), [`presenter.rs`](src/presenter.rs) | Hardware Vulkan surface presentation and WGSL shaders |
| [`aaudio_raw.rs`](src/aaudio_raw.rs), [`audio.rs`](src/audio.rs), [`midi.rs`](src/midi.rs), [`soundfonts.rs`](src/soundfonts.rs) | Low-latency AAudio streaming at the device's native rate (MIDI synthesized at the same rate), device changes, SoundFont loading, and pausing while the app is away; the sounds themselves are played by [`wolf-native`](../wolf-native/) |
| [`adpf.rs`](src/adpf.rs) | `APerformanceHint` session (ADPF, Android 13+) reporting each game frame's work to the scheduler |
| [`cpu_floor.rs`](src/cpu_floor.rs) | A minimum utilization (`uclamp`) for the game's thread (Android 13+), so the scheduler does not leave it on a small core |
| [`vsync_clock.rs`](src/vsync_clock.rs) | Screen deadlines from `AChoreographer` (Android 13+), given to `wolf-host`'s `PhaseLock` to place the game's ticks |
| [`input/`](src/input/), [`haptics.rs`](src/haptics.rs), [`hardware_keys.rs`](src/hardware_keys.rs), [`key_capture.rs`](src/key_capture.rs) | Multi-touch gestures, virtual controls, live layout editor input, gamepads, interactive key capture, and vibration feedback |
| [`speech.rs`](src/speech.rs), [`jni_speech.rs`](src/jni_speech.rs) | Synthetic voice for `<<MS_VOICE_PLAY`: calls Android `TextToSpeech` through JNI (the manifest `<queries>` names the TTS service so Android 11+ can resolve an engine) |
| [`files.rs`](src/files.rs), [`jni_picker.rs`](src/jni_picker.rs), [`all_files.rs`](src/all_files.rs) | Asset mounting, JNI SAF picker bridge, and shared-storage access |
| [`preferences.rs`](src/preferences.rs) | Persistent Android user settings and audio presets |

### One activity per process

The process ends with its activity. winit builds one event loop per process and does not end it
when the activity is destroyed, while Android's main thread waits in `onDestroy` for the native
thread. So `EasyWolfActivity.onDestroy` tells the app, which writes its settings and returns, and
`ProcessEnd` ends the process after one second if it has not. A relaunch of the activity on screen
starts the app again, at most once in three seconds (`RestartRule`). The manifest's
`config_changes` names every kind of change, so that few of them relaunch it.

## Building & Packaging from Source

Always package Android APKs with `tools/package_apk.py` (or the `just apk*` recipes). Running `cargo apk build` directly omits `classes.dex` (`EasyWolfActivity`) and `assets/soundfont.sf2`, so a raw `cargo-apk` output will not start.

Prerequisites: Android SDK (`platforms;android-34`, `build-tools;34.0.0`), Android NDK (r26+), JDK (`javac`), and `cargo-apk`:

```bash
# Install cargo-apk
cargo install cargo-apk --locked

# Build the All-files-access storage APK (dist/android/easywolf.apk)
just apk-storage

# Package a standalone game APK
just apk path/to/game/Data

# Run Clippy checks for Android target
cargo clippy -p wolf-android --target aarch64-linux-android --features all-files --all-targets -- -D warnings
```

---

## In-Depth Documentation

* [**Android Player & Handhelds Quickstart**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html): Sideloading instructions, touch gestures, save data migration, and handheld controller mapping.
* [**Web PWA & Android Packaging Guide**](https://mysterken.github.io/EasyWolf/guides/packaging_mobile_web.html): Packaging standalone game APKs, icons, SoundFonts, and compression levels.
* [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_android/): Public Android crate reference (redirects to `main`).

## Testing & Quality Assurance

```bash
# Run host-side Android crate unit tests
cargo test -p wolf-android
```
