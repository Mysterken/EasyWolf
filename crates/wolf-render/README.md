# wolf-render

[![Docs](https://img.shields.io/badge/docs-internals--render-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_render.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_render/)
[![Coverage](https://img.shields.io/badge/coverage-89.8%25-brightgreen.svg)](https://mysterken.github.io/EasyWolf/coverage/)

> **High-performance 2D software rasterizer, typography engine, and compositor.**

`wolf-render` transforms game scene state into rendered video frames. It handles tilemap compositing, depth-sorted character sprites, picture affine transformations, dialog window boxes, inline icon text layout, and performance telemetry overlays.

The renderer outputs into a platform-agnostic [`FrameBuffer`](src/framebuffer.rs) and knows nothing about GPU contexts or windowing APIs, allowing frontends to present frames via WGPU textures, Softbuffer surfaces, or WebGL canvases.

---

## Architecture & Subsystems

| Module | Responsibility | Key Structs & Types |
| :--- | :--- | :--- |
| [`framebuffer`](src/framebuffer.rs) | Pixel buffer management & blitting primitives | `FrameBuffer`, `PixelFormat` |
| [`tilemap`](src/tilemap.rs) | Multi-layer tile rendering, autotiling, priority passes | `Tilemap`, `render_tilemap` |
| [`sprite`](src/sprite.rs) | Character animation sheets & directional sprites | `Sprite`, `SpriteSheet` |
| [`picture/`](src/picture/) | Affine transforms, rotation, alpha, blend modes | `Picture`, `PictureRenderer`, `BlendMode` |
| [`font_engine`](src/font_engine.rs) | High-precision TrueType / OpenType rasterization | `FontEngine`, `FontFace`, `GlyphCache` |
| [`dialog`](src/dialog.rs) | Message windows, skin frames, choices, cursor pulse | `render_dialog`, `WindowSkin`, `wrap_text` |
| [`diagnostic_hud`](src/diagnostic_hud.rs) | Real-time performance & telemetry overlay (`F1`/`F3`) | `DiagnosticHud`, `PerfStats`, `MemoryStats` |
| [`camera`](src/camera.rs) | 2D camera viewport, fractional panning, shake | `Camera2D` |
| [`transition`](src/transition.rs) | Screen wipes, fades, and mask transitions | `Transition`, `ScreenCapture` |

---

## Core Design Invariants

1. **Pixel-Perfect Rendering Parity:** Math for sprite positioning, camera viewports, and picture anchoring matches original DirectX 9 / DirectDraw fixed-point rasterization.
2. **Deterministic Typography:** Font rendering accounts for glyph advances, shadow offsets, and CJK line wrapping identical to Windows MS Gothic / Mincho styling.
3. **Bounded Memory Cache:** The font engine and texture cache enforce strict memory budgets, evicting cold glyphs and preventing unbounded heap growth.
4. **Zero GPU Dependencies in Core:** The software rasterizer runs anywhere, including headless CI servers, microcontrollers, and WASM web workers without WebGL.

---

## Usage Example

```rust
use wolf_render::{FrameBuffer, Color};

// Create a 640x480 32-bit frame buffer
let mut fb = FrameBuffer::new(640, 480);
fb.clear(Color::rgb(0, 0, 0));

// Drawing and compositing operations modify the framebuffer in memory
assert_eq!(fb.width(), 640);
assert_eq!(fb.height(), 480);
```

---

## In-Depth Documentation

* 📖 [**Software Rasterizer & Picture Transform Engine**](https://mysterken.github.io/EasyWolf/explanation/internals_render.html) — Technical explanation of composite passes, blend equations, and font strike metrics.
* 🦀 [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_render/) — Full public API reference.

---

## Testing & Quality Assurance

```bash
# Run render unit tests
cargo test -p wolf-render

# Run visual and typography regression tests
cargo run -p wolf-host --example inspect_typography -- "Sample Dialog"
```
