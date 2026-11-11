# wolf-web

[![Docs](https://img.shields.io/badge/docs-quickstart--browser-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_browser.html)
[![Web Player](https://img.shields.io/badge/play-live%20web%20player-E65100.svg)](https://mysterken.github.io/EasyWolf/play/)
[![Target](https://img.shields.io/badge/target-wasm32--unknown--unknown-blue.svg)](https://rustwasm.github.io/)

> **In-browser WebAssembly player with drag-and-drop loading and HTTP byte-range streaming.**

`wolf-web` compiles the EASYWolf engine to WebAssembly (`wasm32-unknown-unknown`), enabling players to run WOLF RPG Editor games directly inside modern web browsers (Chrome, Edge, Firefox, Safari) without local installations or plugins.

---

## Key Features

* 🌐 **Drag-and-Drop Instant Play:** Drop any `.zip` game archive or folder directly onto the browser window to start playing immediately.
* ⚡ **HTTP Byte-Range Streaming:** Remote games begin booting within seconds by fetching only required header and map bytes on demand rather than downloading the entire archive upfront.
* 📱 **Touch & Virtual Controls:** Built-in mobile browser support featuring responsive touch D-pad, dynamic joystick, and action buttons.
* 💾 **Browser Save Persistence:** Game saves automatically persist to browser `IndexedDB` / `localStorage` across play sessions.
* 🔌 **PWA & Offline Capability:** Full Progressive Web App support with service worker asset caching for offline play.

---

## Architecture & Subsystems

| Module | Responsibility |
| :--- | :--- |
| [`lib.rs`](src/lib.rs), [`platform.rs`](src/platform.rs) | WASM entry point, JS bridge, requestAnimationFrame tick loop |
| [`canvas.rs`](src/canvas.rs), [`presenter.rs`](src/presenter.rs) | HTML5 Canvas 2D and WebGL2 frame presentation |
| [`audio.rs`](src/audio.rs), [`speech.rs`](src/speech.rs) | Web Audio API sound synthesis and Web Speech API synthesis |
| [`input.rs`](src/input.rs), [`listeners.rs`](src/listeners.rs) | DOM keyboard, mouse, touch, and Gamepad API event listeners |
| [`folder.rs`](src/folder.rs), [`sideload.rs`](src/sideload.rs) | File System Access API & Drag-and-drop file readers |
| [`streaming/`](src/streaming/) | HTTP Range request reader for streaming remote game archives |

---

## Building & Local Development

```bash
# Verify WASM type-checking
just wasm-check

# Build WASM package and launch local web server
just web-drop
```

---

## In-Depth Documentation

* 🚀 [**Web Browser Quickstart Guide**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_browser.html) — How to play, persist saves, and configure browser settings.
* 🔬 [**Web Player Architecture & HTTP Streaming**](https://mysterken.github.io/EasyWolf/explanation/internals_web.html) — Deep dive into WASM memory buffers, Range streaming, and Web Audio mixer.

---

## Testing & Quality Assurance

```bash
# Type-check for the wasm32 target
cargo check -p wolf-web --target wasm32-unknown-unknown
```
