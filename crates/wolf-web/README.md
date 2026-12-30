# wolf-web

[![Docs](https://img.shields.io/badge/docs-quickstart--browser-informational.svg)](https://mysterken.github.io/EasyWolf/tutorials/quickstart_browser.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_web/)
[![Web Player](https://img.shields.io/badge/play-live%20web%20player-E65100.svg)](https://mysterken.github.io/EasyWolf/play/)

> **In-browser WebAssembly player with drag-and-drop loading and HTTP byte-range streaming.**

`wolf-web` compiles the EasyWolf engine to WebAssembly (`wasm32-unknown-unknown`) via `wasm-bindgen`, exposing `WebGame` and `WebRunner` so players can run WOLF RPG Editor games directly inside modern browsers without installations or plugins.

---

## Key Features

* **Drag-and-Drop Instant Play:** Drop any `.zip`, `.7z`, or `.rar` game archive or folder directly onto the browser window to start playing immediately.

* **HTTP Byte-Range Streaming:** Remote games start booting within seconds by fetching only required header and map bytes on demand rather than downloading the entire archive upfront.

* **Client-Side Key Import (`keys.toml`):** Supports importing optional `keys.toml` / game passphrases locally via `localStorage` with zero server uploads.

* **Auto-Boot Hook:** A repacked page can add `<meta name="easywolf-autoboot" content="game.zip">` to its `<head>` to stream that archive on any static host (itch.io, GitHub Pages, Netlify) with no `?stream=` query string. `?stream=` takes precedence; an absent or empty tag keeps the normal drag-and-drop player.

* **Touch & Virtual Controls:** Built-in mobile browser support featuring a responsive round direction pad, dynamic joystick, controller-placed action buttons, and the quick bar at the top edge.

* **Browser Save Persistence:** Game saves automatically persist to `localStorage` across play sessions.

* **Save Anywhere & Message History:** `Page Down` / `Page Up`, a controller's right stick press / `Select`, or the mouse's side buttons. Moments stay in the browser's cache, one for each game.

* **PWA & Offline Capability:** Progressive Web App support with service worker asset caching for offline play.

## Architecture & Subsystems

| Module | Responsibility |
| :--- | :--- |
| [`lib.rs`](src/lib.rs), [`platform.rs`](src/platform.rs) | `WebGame` / `WebRunner` WASM entry points, JS bridge, `requestAnimationFrame` loop |
| [`canvas.rs`](src/canvas.rs), [`presenter.rs`](src/presenter.rs) | WebGL2 frame presentation with HTML5 Canvas 2D fallback |
| [`audio.rs`](src/audio.rs), [`speech.rs`](src/speech.rs) | Web Audio API sound synthesis and Web Speech API synthesis |
| [`input.rs`](src/input.rs), [`listeners.rs`](src/listeners.rs) | DOM keyboard, mouse, touch, IME, and Gamepad API event listeners |
| [`folder.rs`](src/folder.rs), [`js_bytes.rs`](src/js_bytes.rs), [`sideload.rs`](src/sideload.rs), [`pack.rs`](src/pack.rs) | Drag-and-drop file ingestion, JS-heap `ByteSource` backing, `localStorage` save store, and bundled `easywolf.toml` support |
| [`moments.rs`](src/moments.rs) | The moments of "Save anywhere", held in memory and kept by the Cache API |
| [`streaming/`](src/streaming/) | HTTP Range request reader for streaming remote game archives |

## Building & Local Development

```bash
# Verify WASM type-checking and clippy
just wasm-check

# Build WASM package and launch local drag-and-drop server
just web-drop

# Serve a zipped game with HTTP byte-range streaming
just web-stream 8080 path/to/game/Data
```

---

## In-Depth Documentation

* [**Web Browser Quickstart Guide**](https://mysterken.github.io/EasyWolf/tutorials/quickstart_browser.html): How to play, persist saves, and configure browser settings.
* [**Web Player Architecture & HTTP Streaming**](https://mysterken.github.io/EasyWolf/explanation/internals_web.html): Deep dive into WASM memory buffers, Range streaming, and Web Audio mixer.
* [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_web/): Full public WASM export reference.

## Testing & Quality Assurance

```bash
# Type-check for the wasm32 target
cargo check -p wolf-web --target wasm32-unknown-unknown

# Load the built player in a headless Chrome (Node 22 or newer)
just web-check
```
