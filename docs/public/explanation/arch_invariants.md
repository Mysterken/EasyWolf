# Architectural Invariants & Crate Boundaries

Core architectural invariants, memory safety guarantees, and clean-room engineering boundaries governing the EasyWolf workspace.

## Strict Crate Isolation

EasyWolf maintains rigorous unidirectional dependencies and strict isolation boundaries across its workspace:

| Crate | Architectural Role | Allowed Dependencies | Prohibited Concepts |
|:---|:---|:---|:---|
| `wolf-parsers` | Stateless Binary Decoding | `binrw`, `encoding_rs`, `lz4_flex`, `thiserror` | No OS I/O, no filesystem calls, no global state, no windowing. |
| `wolf-core` | Simulation VM & World State | `wolf-parsers`, `regex`, `rustc-hash`, `log` | No OS windowing, no GPU/display drivers, no direct disk writes, no audio hardware access. |
| `wolf-render` | Software Rasterizer & Compositor, GPU scene batcher | `wolf-core`, `wolf-parsers`, `skrifa`, `zeno`, `image`, `bytemuck`, `etagere`, `thiserror`, target-gated `rayon`; `wgpu` and `log` only with the `gpu` feature | No GPU API bindings without the `gpu` feature (and never `gl` or surfaces: offscreen targets only), no windowing (`winit`), no OS filesystem APIs. |
| `wolf-video` | Video decoders and playback clock | `wolf-render`, `ogg`, `rusty_h264-decoder`, `symphonia`, `bytemuck` | No OS I/O, no threads, no clock: a video is opened from its bytes. |
| `wolf-host` | Platform Abstraction Bridge | `wolf-core`, `wolf-parsers`, `wolf-render`, `wolf-video`, `miniz_oxide`, `encoding_rs`, `fontdb`, `bytemuck`, `log`, `rayon`; feature-gated `winit`, `rodio`, `rustysynth`, `sevenz-rust2`, `rars` | No UI toolkit (`slint` lives in `wolf-host-ui`); encapsulates all VFS mounts, audio callbacks, and surface blit formatting. |
| `wolf-native` | Shared part of the native front ends (sound player) | `wolf-core`, `wolf-host` (`native-audio`), `rodio` | No window, no device of its own: a front end hands it its output stream. |
| Frontends | Native Presentation Shells | `wolf-host`, `wolf-host-ui`, core crates | Zero simulation logic; handles only OS window lifecycle, touch events, and display canvas presentation. |

## Clean-Room Engineering Boundary

EasyWolf is engineered strictly as an independent, clean-room implementation of the WOLF RPG Editor runtime:

- **Specification-Driven:** Every opcode, file format decoder, and simulation rule is backed by clean-room behavioral specifications and regression test suites.
- **Zero Raw C Copy-Pasting:** Raw pointer arithmetic and unchecked memory casts from legacy x86 C++ runtimes are never transliterated into Rust. All algorithms are built with safe Rust abstractions, slice iterators, and strongly typed enums.
- **Empirical Regression Suites:** Automated golden tests verify frame-accurate equivalence across thousands of opcode sequences, text layouts, and collision routes.

## Bounds, Overflow, and Memory Safety

1. **Zero `unsafe` in Core Crates:**
   The simulation and parsing engines (`crates/wolf-core/src/`, `crates/wolf-parsers/src/`, `crates/wolf-render/src/`) contain **zero `unsafe` blocks**. All memory access is checked and verified at compile time by the Rust borrow checker.
2. **Explicit Saturating Arithmetic:**
   Legacy 32-bit x86 runtimes often relied on undefined integer overflow behaviors. EasyWolf explicitly prevents arithmetic panics:
   - Variable expressions are evaluated in 64-bit integer precision.
   - Results are clamped to $\pm 2,000,000,000$ (`VARIABLE_LIMIT`) before being stored back to 32-bit integer variables.
   - Increment/decrement operations employ saturating math (`saturating_add`, `saturating_sub`).
3. **Robust Malformed Data Handling:**
   Parsers in `wolf-parsers` validate array bounds, string length prefixes, and Huffman table checksums before allocation. Corrupted archive slices or invalid map commands return structured `Result` errors rather than panicking.

## Steady-State Zero Allocation Guarantee

To eliminate garbage collection pauses and frame pacing spikes on resource-constrained platforms (such as mobile devices, WebAssembly, and handheld consoles):

- **Zero Allocations per Tick:**
  During steady-state gameplay simulation, the hot execution loop (`EventRunner::tick`) performs **zero heap allocations per tick**.
- **Pre-Allocated Execution Pools:**
  Event interpreter stacks, scratch vectors, command arguments, and picture movement tables are pre-allocated upon map load and recycled across ticks.
- **Continuous Memory Verification:**
  A dedicated regression test suite (`tests/steady_state_zero_alloc.rs`) instruments the global allocator with a counting hook to verify that zero byte allocations occur during steady-state walking, event interpretation, and variable arithmetic.

## Platform-Agnostic Compilation Matrix

The core simulation pipeline compiles identically across all supported Tier-1 and Tier-2 targets:

| Target Triple | Platform | Runtime Environment |
|:---|:---|:---|
| `x86_64-unknown-linux-gnu` | Linux & Steam Deck | Native Desktop (`wolf-desktop`) |
| `x86_64-pc-windows-msvc` | Windows 64-bit (10 / 11) | Native Desktop (`wolf-desktop`) |
| `i686-pc-windows-msvc` | Windows 32-bit (Legacy & Embedded) | Native Desktop (`wolf-desktop`) |
| `aarch64-linux-android` | Android (Handhelds & Phones) | NativeActivity NDK (`wolf-android`) |
| `wasm32-unknown-unknown` | Modern Web Browsers | WebAssembly / WebGL2 (`wolf-web`) |
| `aarch64-apple-darwin` | macOS (Apple Silicon) | Native Desktop (`wolf-desktop`) |
| `x86_64-apple-darwin` | macOS (Intel) | Native Desktop (`wolf-desktop`) |

---

## Next Steps & Related Documentation

- **Architecture Overview:** Return to [Architecture & Subsystems](../architecture.md).
- **Pipeline Data Flow:** Read [Pipeline Data Flow & Tick Sequencing](arch_pipeline.md).
- **Codebase Internals:** Read [wolf-core Architecture](internals_core.md) and [wolf-render 2D Compositing](internals_render.md).
- **Verification Harness:** Review [Regression & Golden Audits](../guides/contrib_regression.md).