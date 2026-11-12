# wolf-android

[![Docs](https://img.shields.io/badge/docs-quickstart--android-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html)
[![Download APK](https://img.shields.io/badge/download-Android%20APK-3DDC84.svg?logo=android&logoColor=white)](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk)
[![Target](https://img.shields.io/badge/target-aarch64--linux--android-blue.svg)](https://developer.android.com/ndk)

> **Native Android runtime with console game library shelf and virtual touch controls.**

`wolf-android` is the native Android frontend for EasyWolf. Built as a high-performance `NativeActivity` application using `cargo-apk`, it delivers a console-grade handheld gaming experience for Android smartphones, tablets, and dedicated gaming devices (e.g., AYN Odin, Retroid Pocket, Razer Edge).

---

## Key Features

* 📱 **Console Shelf Launcher:** Automatically organizes imported games into visual cards with extracted icons, play time tracking, and customizable metadata.
* 🎮 **Customizable Virtual Touch Controls:** Configurable touch D-pad, 8-way directional pad, floating analog joystick, or drag-to-walk navigation with tactile vibration haptics.
* 🕹️ **Hardware Gamepad Support:** Native zero-configuration support for physical USB-C and Bluetooth gamepads (Xbox, DualSense, Switch Pro, Retroid, Odin).
* ⚡ **Low-Latency AAudio & Vulkan WGPU:** Direct hardware rendering via Vulkan (`wgpu`) combined with ultra-low-latency sound synthesis via Android AAudio.
* 📂 **Scoped Storage & SAF Integration:** Seamless game import from `.zip` archives or folders using the Android Storage Access Framework document picker.

---

## Architecture & Subsystems

| Module | Responsibility |
| :--- | :--- |
| [`lib.rs`](src/lib.rs), [`app/`](src/app/) | `NativeActivity` lifecycle, JNI event loop, launcher state machine |
| [`launcher_scene.rs`](src/launcher_scene.rs) | Console game shelf scene, game cards, settings drawer |
| [`gpu.rs`](src/gpu.rs), [`presenter.rs`](src/presenter.rs) | Hardware Vulkan surface presentation and WGSL shaders |
| [`aaudio_raw.rs`](src/aaudio_raw.rs), [`audio.rs`](src/audio.rs) | Low-latency AAudio streaming, device changes, SoundFont loading |
| [`input/`](src/input/), [`haptics.rs`](src/haptics.rs) | Multi-touch gesture recognition, virtual controls, vibration feedback |
| [`picker.rs`](src/picker.rs), [`jni_picker.rs`](src/jni_picker.rs) | Android SAF document picker and sandboxed asset import |
| [`preferences.rs`](src/preferences.rs) | Persistent Android user settings, key mappings, and audio presets |

---

## Building from Source

Building `wolf-android` requires the Android NDK (r25+) and `cargo-apk`:

```bash
# Install cargo-apk
cargo install cargo-apk --locked

# Build optimized release APK
cargo apk build -p wolf-android --release

# Run Clippy checks for Android target
cargo clippy -p wolf-android --target aarch64-linux-android --all-targets -- -D warnings
```

The resulting package is output to `target/release/apk/wolf-android.apk`.

---

## In-Depth Documentation

* 🚀 [**Android Handhelds Quickstart Guide**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_android.html) — Sideloading instructions, touch gestures, save data migration, and handheld controller mapping.
* 📚 [**Packaging Standalone Android Games**](https://mysterken.github.io/EasyWolf/guides/packaging_standalone_game.html) — How to package a game into a dedicated branded APK.

---

## Testing & Quality Assurance

```bash
# Run host-side Android crate unit tests
cargo test -p wolf-android
```
