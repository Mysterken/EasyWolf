# wolf-render

[![Docs](https://img.shields.io/badge/docs-internals--render-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_render.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_render/)
[![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fmysterken.github.io%2FEasyWolf%2Fcoverage%2Fbadge-wolf-render.json)](https://mysterken.github.io/EasyWolf/coverage/)

> **High-performance 2D software rasterizer, typography engine, and compositor.**

`wolf-render` transforms game scene state into rendered video frames (`#![forbid(unsafe_code)]`). It handles tilemap compositing, depth-sorted character sprites, picture affine transformations, dialog window boxes, inline icon text layout, and performance telemetry overlays.

The renderer outputs into a platform-agnostic [`FrameBuffer`](src/framebuffer.rs) and knows nothing about windowing APIs, allowing frontends to present frames via WGPU textures, Softbuffer surfaces, or WebGL2/Canvas. The [`gpu`](src/gpu/mod.rs) module turns the same scenes into batched GPU quads; its `wgpu` 31 renderer sits behind the optional `gpu` feature, draws offscreen, and is held to the CPU rasterizer by parity tests.

---

## Architecture & Subsystems

| Module | Responsibility | Key Structs & Functions |
| :--- | :--- | :--- |
| [`framebuffer`](src/framebuffer.rs) | Pixel buffer management & blitting primitives | `FrameBuffer`, `Color` |
| [`scene`](src/scene.rs) | Top-level scene compositing & pass orchestration | `Scene`, `PictureStack`, `render_scene` |
| [`tilemap`](src/tilemap.rs) | Multi-layer tile rendering, autotiling, priority passes | `TileMapView`, `render_layer`, `render_autotile` |
| [`sprite`](src/sprite.rs), [`entity`](src/entity.rs) | Character sprite sheets, depth sorting & shadows | `draw_player`, `RenderEntity`, `depth_sorted` |
| [`picture`](src/picture/mod.rs) | Affine transforms, rotation, alpha, blend modes, image filters | `PictureLayer`, `PictureOrder`, `render_pictures`, `BilinearCache`, `TextPictureCache`, `FilteredTextureCache` (cached Command 290 HSB/Gauss/Invert/Level filters) |
| [`font_engine`](src/font_engine.rs) | High-precision TrueType / OpenType rasterization | `FontEngine`, `PictureText`, `FONT_SLOTS` |
| [`dialog`](src/dialog/mod.rs), [`text_layout`](src/text_layout.rs) | Message windows, skin frames, choices, cursor pulse | `render_dialog`, `WindowSkin`, `wrap_text` |
| [`diagnostic_hud`](src/diagnostic_hud/mod.rs) | Real-time performance & telemetry overlay (`F1`/`F3`) | `DiagnosticHud`, `PerfStats`, `MemoryStats` |
| [`camera`](src/camera.rs) | 2D camera viewport, fractional panning, unified integer rounding (`rounded_origin`), shake | `Camera2D` |
| [`transition`](src/transition.rs), [`tone`](src/tone.rs) | Screen wipes, fades, flashes, and mask transitions | `apply_transition`, `apply_screen_tone` |
| [`gpu`](src/gpu/mod.rs) | Hardware scene rasterizer: `etagere` atlases, quad batching, WGSL shaders, frame figures; `wgpu` 31 renderer with the `gpu` feature | `DrawList`, `SceneQuads`, `TextureKey`, `KeyCache`, `GpuFrameStats`, `GpuRenderer` (`gpu` feature) |
| [`picture::gpu_bake`](src/picture/gpu_bake.rs) | Text and window pictures and other CPU-drawn layers for the GPU frames, composited by source-over | `PictureBakes`, `CroppedLayer`, `additive_remainder` |

## Core Design Invariants

1. **Pixel-Perfect Rendering Parity:** Classic integer math for sprite positioning, camera viewports, and picture anchoring matches original fixed-point rasterization; hardware subpixel scrolling activates explicit float quad positioning (`FLOAT_AXIS`) and per-quad sharp bilinear sampling (`SHARP_BILINEAR`) only when enabled.
2. **Deterministic Typography:** Font rendering accounts for glyph advances, shadow offsets, and CJK line wrapping cleanly.
3. **Bounded Memory Cache:** The font engine enforces cache budgets, avoiding unbounded heap growth.
4. **Zero GPU Dependencies by Default:** The software rasterizer runs anywhere, including headless CI servers and WebAssembly targets; `wgpu` is only built with the `gpu` feature, and its tests skip on a machine with no adapter (a software one such as lavapipe counts).
5. **Byte-Identical Parallel Passes:** Large software passes (UI scale enlargement, screen tone and flash, large stretched/bilinear blits sliced to their visible rows, free-transform quads) run in row strips on all cores (`rayon`) from 409,600 pixels on (640 x 480 stays on one thread; 800 x 600 and larger are split), writing exactly the bytes of the sequential pass; `wasm32` runs them in sequence.

## Usage Example

```rust
use wolf_render::{Color, FrameBuffer};

// Create a 640x480 32-bit frame buffer
let mut fb = FrameBuffer::new(640, 480);
fb.clear(Color::rgb(0, 0, 0));

// Drawing and compositing operations modify the framebuffer in memory
assert_eq!(fb.width, 640);
assert_eq!(fb.height, 480);
```

---

## In-Depth Documentation

* [**Software Rasterizer & Picture Transform Engine**](https://mysterken.github.io/EasyWolf/explanation/internals_render.html): Technical explanation of composite passes, blend equations, and font strike metrics.
* [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_render/): Full public API reference.

## Testing & Quality Assurance

```bash
# Run render unit tests
cargo test -p wolf-render

# With the GPU renderer's offscreen parity tests (skipped without a wgpu adapter)
cargo test -p wolf-render --features gpu

# Run visual and typography regression tests
cargo run -p wolf-tools --bin inspect_typography -- "Sample Dialog"
```
