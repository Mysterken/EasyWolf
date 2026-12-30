# wolf-render: 2D Rasterization & Compositing

Technical breakdown of the `wolf-render` crate: pure CPU software rasterizer, optional batched GPU renderer, 7-slot picture stack, typography engine, dialog system, and screen transitions.

## Crate Responsibilities

`wolf-render` translates scene descriptions and picture state from `wolf-core` into visual pixels:
- Deterministic CPU software rasterizer drawing into a row-major `FrameBuffer` (`Vec<Color>`).
- Multi-layer tilemap rasterization supporting dynamic layer counts with software autotile quarter-slicing.
- Depth-sorted character sprite rendering with shadows, animation walking cycles, and direction facing.
- 7-slot picture compositing engine with scaling, rotation, quad pinning, and 4 hardware-equivalent blend modes.
- TrueType/OpenType font rasterization with pixel-accurate GDI proportional advances, ruby text, and inline icons.
- 9-slice window skin dialogs, choice menus, rule-based image wipe transitions, and developer diagnostic overlays.

## Pure-Rust CPU Rasterization Architecture

`wolf-render` is built around a **pure-Rust CPU software rasterizer**, which stays the reference (the oracle) for every other way of drawing a frame:
- **Zero OS / GPU Driver Dependencies by default:** without features the crate contains no `wgpu`, DirectX, Vulkan, or OpenGL bindings. It compiles to any target (`wasm32-unknown-unknown`, Android NDK, or headless Linux/Windows).
- **Contiguous RGBA Framebuffer:** All drawing operations rasterize directly into `FrameBuffer`, wrapping a contiguous linear vector of 32-bit `Color` pixels (`pub pixels: Vec<Color>`).
- **Parallel full-screen passes:** on a pass covering at least 409,600 pixels (640 x 640), the passes that touch many pixels (the UI scale's enlargement `FrameBuffer::upscale_into`, the screen tone and flash, large stretched/bilinear picture blits sliced strictly to their visible row bounds, and a free-transform picture's quad) are cut into two strips of whole rows (at least 16,384 pixels per strip) on `rayon`'s threads; more strips would wake more threads several times a frame and cost more processor time. Smaller frames such as 640 x 480 and `wasm32` (no threads, no `rayon`) stay on the calling thread to avoid per-frame worker wake overhead. Each row is written from its own inputs only, so the output is byte-identical to the sequential pass. A stretch of a picture at its cell's own size is never filtered, bilinear mode or not: it is the plain copy, with no per-pixel mixing and no blur on an odd-sized sprite. Map zoom (both zoom-out below 100% and zoom-in above 100%) draws the panorama, tiles, shadows, and characters directly at their zoomed coordinates and sizes (`ZoomedDraw`) over the inverse-mapped visible map region, avoiding full-screen scratch layers and matching native crispness.
- **Cached Picture Image Filters (`FilteredTextureCache`):** File pictures with Command 290 image filters (Types `21` Relative HSB, `22` Absolute/Colorize HSB, `23` Gaussian Blur, `24` Invert, `26` Level; cleared by Type `27`, `25`, or reload) are cached by `(file, filter_stack)` for both CPU and GPU rendering with automatic invalidation on texture reload or eviction.
- **Decoupled GPU Presentation:** Presentation to screen surfaces (via `wgpu` texture upload or `softbuffer` blitting) is handled by the outer frontend crates (`wolf-desktop`, `wolf-web`, `wolf-android`); `wolf-render` never opens a window or a surface.

## Hardware Scene Rasterizer (`gpu` module)

The `gpu` module draws the same scenes with the GPU. It is split in two:

- **Always built (GPU-agnostic):** `gpu::DrawList` holds a frame as textured quads and full-screen effects in WOLF RPG's painter order, with the textures they read (keyed by `gpu::TextureKey` so static textures are uploaded to VRAM once, while playing video streams overwrite their assigned slot or planar YUV420 `Y/U/V` surfaces in place as frames advance; `gpu::KeyCache` keys a host's long-lived textures by content once and confirms them each frame from a sample of their pixels). `DrawList::fingerprint` computes a 128-bit hash of the frame's target size, clear color, commands, and texture revisions so identical static scenes can skip redundant GPU work and desktop presents cleanly. `gpu::scene::SceneQuads` fills it from the CPU renderer's own scene pieces (tile layers, characters, the stacked Ver 2 picture slots and the legacy order's insets, panorama, fog, pictures), through the very walks the CPU draws with, so both draw the same things in the same order. `gpu::atlas` packs textures into adaptive pages with `etagere` (starting small at 1024 x 1024 for light footprints and growing up to 2048 x 2048 as needed; images of at least 1024 x 768 get a standalone texture whose GPU surface is reused on same-size replacement), with an RGBA atlas for tiles, sprites and pictures and a single-channel atlas for glyph and rule masks. The WGSL shaders live in `gpu::shaders` (including `quad_yuv.wgsl` for hardware BT.601 planar YUV420 video compositing) and are validated with `naga` by the unit tests.
- **`gpu` feature:** `gpu::GpuRenderer` executes a `DrawList` with `wgpu` 31 into an offscreen `Rgba8Unorm` target (premultiplied alpha): one instanced draw call per run of quads sharing a blend and a texture page, the Command 150 blend modes as blend states, and the screen tone, flash, transitions (from frames captured in VRAM), rule wipes, map zoom, the UI scale's enlargement and zoomed map layers as full-screen passes, and pastes of a captured frame at an offset as texture copies. Startup compiles only the `Normal` quad pipeline upfront and builds the remaining blend, YUV, and effect pipelines lazily on first use or progressively during idle frames (`warm_next_pipeline`), backed by a persistent on-disk `wgpu::PipelineCache` on Vulkan adapters (`GpuRenderer::new_with_cache`). It reports each frame's figures (`GpuFrameStats`: draw calls, quads, passes, uploads, atlas pages, VRAM), caps its atlases at a budget, gives unused textures back under memory pressure (`trim`), and loads and reads back capture slots.

The shaders read texels with `textureLoad` and compute in integers on the `0..=255` scale with the CPU's formulas (stretch quotients, bilinear taps and weights, brightness up to 510, opacity rounding, the effects' mixes). When `subpixel_scrolling` is active on a `wgpu` surface (`output_size` passed to `EngineHost::render_frame_at`), `SceneQuads` can target display resolution directly and tag scrolled layers with `wolf_render::gpu::flag::FLOAT_AXIS` (`f32` vertex origins whose adjacent tile quads share exact seam coordinates to eliminate 1 px cracks) and `wolf_render::gpu::flag::SHARP_BILINEAR` sampling while `effect.wgsl` scales transition and rule wipe coordinates to the active target size; the CPU software rasterizer and classic integer mode leave fractional offsets off and use unified integer rounding (`Camera2D::rounded_origin()`). The offscreen parity tests render the same scenes on both and require axis-aligned quads within 2/255 per channel and the effects bit-exact; rotated and free-transform pictures interpolate their texel coordinates in `f32`, so a pixel exactly on a texel edge may differ (at most 0.5 % of the frame in the tests).

### Whole frames on the GPU

`wolf-host`'s `gpu` feature (enabled by `wolf-desktop` and `wolf-android`) lets a host draw its frames this way: with a renderer attached (`EngineHost::attach_gpu_renderer`, made on the presenter's own device), `EngineHost::render_frame_at` (with `EngineHost::render` as the `alpha = 1.0` wrapper) builds the frame's `DrawList` step by step as the CPU frame goes (the map scene in its picture order, the screen tone, the UI scale's enlargement, the screen pictures, the flash, the windows, the pictures from 100,000, the transition) and the desktop or Android presenter samples the renderer's offscreen output directly in place (falling back to a VRAM copy only when direct sampling is unavailable), then scales, filters and overlays it as before. No frame is rasterized or uploaded by the CPU.

What the GPU would need its own copy of the CPU's logic for is drawn by the CPU rasterizer itself into transparent layers, kept while unchanged (and shifted across scroll or origin changes when unclipped, without re-baking or cloning unchanged `Picture` state), and composited by source-over, which is associative: text and window pictures (`PictureBakes`; filled `<SQUARE>` windows are emitted directly as a white-texel GPU quad, and normal-blend unclipped pictures decouple translation, scale, opacity, and non-over-bright tint onto GPU quads without re-baking), the message, choice and input windows, the tap's pulse and the developer overlays (`CroppedLayer`). A text or window picture with an additive, subtractive or multiplying blend is baked as one layer composited normally, which the GPU draws with that blend (a picture brighter than 255 in any channel adds a second layer holding only the brightness above it). The CPU draws such a text picture the same way, as one image: its glyphs, rubies, borders, shadows and icons are composited first, then blended. The choice cursor, drawn additively, is cached as its own compact cursor texture (`choice_cursor_image`) and composited directly by the GPU as an additive quad so pulsing does not redraw or crop the window layer. Map zoom (both zoom-in and zoom-out) draws the panorama, the tiles, the shadows and the characters directly stretched to their zoomed places (`SceneQuads::map_zoom`), the characters with their tint and opacity applied to each texel before a bilinear mix (`Filter::BilinearToned`) and their half see-through feet as a band of the cell at its own opacity (`RowBand`), as the CPU's image of the character holds them. "Extend Map" draws the wide scene, captures it, cuts the game's frame from its middle for the pictures, windows and transition, and pastes that frame back into the middle of the (enlarged) wide scene (`Effect::Paste`). Every frame is drawn on the GPU; the F3 HUD's `GPU:` line shows its figures.

The CPU frame buffers are not drawn while the GPU draws: what reads them during a tick (a transition's frozen frame, a `<SCREENSHOT>` picture) reads the GPU's last frame back first (`EngineHost::sync_cpu_frame`). The headless tools (`golden_compare`, `explore_game`, `render_map`, the benchmarks), `--renderer software` and a device without a usable adapter draw every frame on the CPU. The browser front end keeps the CPU frames and its WebGL2 presenter: `wgpu` and `naga` would add megabytes to the `.wasm` download for frames the CPU already draws in time there.

## Multi-Layer Tilemaps and Software Autotiles

Map scenes are rendered through `render_scene`:
- **Dynamic Layer Iteration:** Dynamically iterates across all tile layers (`0..scene.tilemap.map.layer_count`), rather than being constrained to a fixed 3 layers.
- **Star & Triangle Pass Separation:** Tiles marked with star passability are rendered in an elevated pass above characters. Triangle tiles are interleaved with character foot-row depth sorting in the stacked scene pipelines (`render_scene_stacked`, `render_scene_with`).
- **Software Autotile Quarter-Slicing:** Autotiles use a 5-row pattern (outer corner, vertical strip, horizontal strip, inner corner, center). Tile quarters (8×8 px sub-tiles for 16 px tiles) are resolved in software via `autotile_quarters` and blitted directly to the framebuffer with animated frame cycling.

## 7-Slot Picture Compositing Engine

Pictures are stored in an unbounded `BTreeMap<i32, Picture>`, partitioned across the **7-Slot Picture Behavior Ver 2 Stack** (`PictureSlot`):

1. `UnderneathAll` (IDs `<= -400,000`): Under every map element, including the panorama.
2. `AbovePanorama` (IDs `-399,999 .. -300,000`): Above panorama, under base tile layer 0.
3. `AboveBaseTiles` (IDs `-299,999 .. -200,000`): Above base tiles, under characters and triangle tiles.
4. `AboveCharacters` (IDs `-199,999 .. -100,000`): Above characters, under star passability tiles.
5. `AboveStars` (IDs $-99{,}999 \dots -1$): Above star tiles, under fog and screen tone pass.
6. `AfterScene` (IDs $0 \dots 99{,}999$): Screen-space pictures rendered over fog; unaffected by screen tone.
7. `AfterWindows` (IDs $\ge 100{,}000$): Screen-space pictures drawn on top of dialogue boxes and choice prompts.

*(Legacy Ver 1 games use `BehindGround` and `OverGround`).*

<div id="picture-stack-widget" class="internals-widget-container">
  <div class="internals-widget-header">
    <div class="internals-widget-title">
      <span>Interactive 7-Slot Picture Layer Visualizer</span>
      <span class="widget-badge">COMPOSITOR Z-ORDER</span>
    </div>
  </div>
  <p style="font-size: 12.5px; color: var(--fg); margin-bottom: 14px;">
    Click any picture layer below to inspect its compositing stage, Z-order bounds, and screen tone tint immunity:
  </p>
  <div class="picture-stack-container">
    <div class="picture-layer-row" data-layer="7">
      <span class="layer-rank">Layer 7</span>
      <span class="layer-name">AfterWindows (Picture IDs &ge; 100,000)</span>
      <span class="layer-tag immune">IMMUNE TO SCREEN TONE</span>
    </div>
    <div class="picture-layer-row" data-layer="6">
      <span class="layer-rank">Layer 6</span>
      <span class="layer-name">AfterScene (Picture IDs 0 .. 99,999)</span>
      <span class="layer-tag immune">IMMUNE TO SCREEN TONE</span>
    </div>
    <div class="picture-layer-row" data-layer="5">
      <span class="layer-rank">Layer 5</span>
      <span class="layer-name">AboveStars (Picture IDs -99,999 .. -1)</span>
      <span class="layer-tag tintable">Affected by Tone</span>
    </div>
    <div class="picture-layer-row active" data-layer="4">
      <span class="layer-rank">Layer 4</span>
      <span class="layer-name">AboveCharacters (Picture IDs -199,999 .. -100,000)</span>
      <span class="layer-tag tintable">Affected by Tone</span>
    </div>
    <div class="picture-layer-row" data-layer="3">
      <span class="layer-rank">Layer 3</span>
      <span class="layer-name">AboveBaseTiles (Picture IDs -299,999 .. -200,000)</span>
      <span class="layer-tag tintable">Affected by Tone</span>
    </div>
    <div class="picture-layer-row" data-layer="2">
      <span class="layer-rank">Layer 2</span>
      <span class="layer-name">AbovePanorama (Picture IDs -399,999 .. -300,000)</span>
      <span class="layer-tag tintable">Affected by Tone</span>
    </div>
    <div class="picture-layer-row" data-layer="1">
      <span class="layer-rank">Layer 1</span>
      <span class="layer-name">UnderneathAll (Picture IDs &le; -400,000)</span>
      <span class="layer-tag tintable">Affected by Tone</span>
    </div>
  </div>
  <div class="archive-detail-card" style="margin-top: 14px;">
    <div class="archive-detail-grid">
      <div class="archive-detail-metric">
        <div class="metric-label">Z-Order &amp; Slot Range</div>
        <div class="metric-val pic-metric-z">Layer 4: AboveCharacters (IDs -199,999 .. -100,000)</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Screen Tone Tinting</div>
        <div class="metric-val pic-metric-tint" style="color: #38bdf8;">Yes (Tinted by EventWorld.screen_tone)</div>
      </div>
      <div class="archive-detail-metric">
        <div class="metric-label">Compositing Stage</div>
        <div class="metric-val pic-metric-stage">Above Characters &amp; Triangle Tiles, Under Star Tiles</div>
      </div>
    </div>
    <div style="font-size: 12.5px; line-height: 1.5; color: var(--fg); padding-top: 8px; border-top: 1px dashed rgba(128,128,128,0.2);">
      <strong style="color: #ff7043;">Common Engine Use Cases:</strong> <span class="pic-metric-use">Map-anchored lighting overlays, weather effects below roofs, and actor overlays.</span>
    </div>
  </div>
</div>

### Blend Modes and Quad Transforms
- **4 Blend Modes:** `Normal` (standard alpha), `Add` (additive blending), `Subtract` (subtractive darkening), and `Multiply` (multiplicative blending). Opcode header `0xF` preserves the current mode.
- **Quad Transforms:** Supports center/top-left anchor rotation, non-uniform scaling (including negative scale mirroring, about the anchor point: the box stands on the other side of it), and free-transform quad mapping with 4-corner coordinate pinning (`Corners = [(i32, i32); 4]`). How the box of a stretched file picture anchored at its center or a corner is placed follows the build of the game executable: v3 builds 3.207 to 3.688 halve the truncated size in whole pixels, other v3 builds round each fractional edge toward zero, and pre-2.20 builds round it down. Without a known executable, data before 3.00 rounds down and later data uses whole pixels.
- **Color Tints:** Additive RGB channel tint offsets (`PictureEffects::tint`) modify pixel colors per-channel without altering alpha.

## Typography & Font Rasterization Engine

The typography subsystem (`FontEngine`, `text_layout.rs`) delivers pixel-accurate Japanese text:
- **Pure-Rust Rasterization:** TrueType, CFF and CFF2 (variable, at the default instance) outlines read in place by `skrifa` and filled by `zeno` into exact-area 8-bit coverage, curves flattened to 1/64 pixel (`font_face.rs`), with bitmap strike fallback (`bitmap_strike.rs`) and zero C dependencies. Outlines are unhinted by default, as the font-thickness stem dilation was fitted to unhinted outlines; `FontEngine::set_hinting` (and the typography inspector's `--hinted`) runs the fonts' TrueType bytecode for comparison against native captures.
- **GDI-Proportional Advances:** Calibrated font metrics emulate Windows GDI proportional character spacing and bold weight simulation (`lfWeight = 500`).
- **Rich Text Extensions:** Supports ruby furigana text layout (`PlacedRuby`), inline icon codes (`\i[n]`), font size overrides (`\s[n]`), color codes (`\c[n]`), and font face changes (`\f[face]`).
- **Multi-Slot Font Architecture:** Manages 4 game font configuration slots (`Game.dat` primary font 0 and sub-fonts 1–3) plus 3 fixed fallback slots, the fallback, symbol and Hangul faces (`TOTAL_SLOTS = 7`). Rasterized glyph bitmaps (`Raster`) are cached in a capacity-bounded table (`CACHE_LIMIT = 4096`) of two generations: when the current generation fills (2,048 glyphs) it becomes the previous one and the older glyphs are dropped, while a glyph drawn again moves back into the current generation, so the text on screen is never rasterized again all at once. Border outlines (`\E`) grow a glyph by a disc read from a constant table of row half-widths, allocating nothing per glyph.

- **Text Picture Cache (`TextPictureCache`):** A text picture's layout, and for turned, zoomed or retro (logical-layer) text the image of its glyphs, are kept by picture ID across frames. An entry is rebuilt when the picture's text, the font engine's state (`FontEngine::generation`, which changes only when a font, size, spacing, shadow, thickness or text-color setting actually changes), the surface scale, or the size of an icon or `\img` it shows changes; the image is redrawn as a typewriter reveals more of it. Entries of pictures a frame did not draw (erased or hidden) are dropped at the frame's end. Opacity, tint and blend are applied at draw time, so the cached and uncached paths produce the same pixels.
- **Box Height:** a text is as tall as its lowest line: the line's top plus its largest font, as last recorded. `\ay[n]` and `\my[n]` move the pen up or down; games on an executable from 3.678 with data of 3.66 or later record the line before the move, all others after it. A line that ends in one of them is therefore taller or shorter between the two, which moves a picture anchored at its bottom or center.
- **Glyph Placement:** smoothed text is drawn several times larger and reduced. The reduction starts at the glyph's own left edge, which lands on the whole pixel `(origin + N / 4) / N`, so the fraction of a glyph's left bearing is rounded away, as `Game.exe` does it. Emboldened `TrueType` glyphs are still reduced from the pen.
- **Text Borders:** a border (`\E` = 1, `\wE[n]` = n) is measured in screen pixels at every scale, as `Game.exe` draws it: the outline is n pixels thick, each glyph's cell is its advance plus 2n, and the face sits n pixels into the cell. Game.exe draws a game of 320 x 240 or less on a 2x surface, so there a border adds n logical pixels per glyph, and 2n in a larger game. Command `124` measures a text picture at that native scale (`wolf_render::picture::text_size_scaled`, from `wolf-host`), however the host presents the game.

## Frame-to-Frame Buffer Reuse

Steady frames reuse their working buffers instead of allocating them again:
- **Scratch pools (`scratch.rs`):** The full-frame layers of a zoomed map, the copy a zoom pass reads from, the source-column tables of stretched pictures, and the `(z_order, id)` order of a picture slot come from small per-thread pools (at most 4 buffers each, none larger than a 4K frame), reset in place on each use.
- **Borrowed typewriter views (`TextLayout::view`):** A typewriter's partial text is drawn from slices of the full layout (`TextView`) rather than copied.
- **Host-held buffers:** The host keeps the character list, the retro windows' logical frame and its comparison copy, and the deferred retro glyph list between frames, emptying them for reuse.

## Dialog & Window Skin System

Dialogue and UI presentation are managed in `dialog/` (`message_box.rs`, `wrap.rs`, `choice_box.rs`, `key_input_box.rs`):
- **9-Slice Window Skins:** Stretches custom WOLF RPG window skins (`WindowSkin`) with corner preservation, stretched border edges (`DrawExtendGraph` equivalent), and background translucency.
- **Choice Menus:** Interactive choice boxes (`render_choices_colored`) with cursor pulse animations (`CursorPulse`). Options without a `\c` code draw in row 0 of the game's "Text Colors" (white when it has none).
- **Continue Indicator:** Prompts player confirmation via animated vertical frame cycling when `Text_Pause.png` is provided (5 ticks per frame), or renders a clean 5×3 downward indicator triangle fallback.

## Screen Transitions, Tones, and Flashes

Visual screen state changes are evaluated in `transition.rs` and `tone.rs`:
- **Rule-Based Wipe Transitions (`apply_rule_transition`):** Command 162 transitions evaluate a grayscale rule image texture; pixel luminance determines the wipe progression curve across a 64-level soft border blend range (`0x40`).
- **Linear Fades:** Smooth fade-in and fade-out to black or white over $N$ ticks.
- **Color Tones:** Applies integer channel offsets:
  $$C_{\text{final}} = \frac{C_{\text{src}} \times (255 + \text{offset})}{255}$$ clamped to $[0, 255]$.
- **Screen Flashes:** Multi-tick additive screen flashes with independent decay rates.

## Screen Mask (Command 290 Target 3)

Command 290 with target 3 drives a screen mask: `wolf_core::screen_mask::MaskState` records the fills (types 3 / 4) and image writes (types 5 / 6) since the last reset (type 0), and the mask flags live on each `Picture` (types 1 / 2), on each `EventActor` (types 7 / 8, the hero, the followers and map events) and on the map (types 9 / 10).

- `wolf_render::screen_mask::ScreenMask::rasterize` replays the writes into a screen-sized buffer, one byte per pixel (`0` shown, `0xFF` hidden). A type 5 write shows under the image's dark opaque pixels (`(r + g + b) / 3 < 128`); a type 6 write hides under its bright ones. A centered write is offset by half the image's size. The host keeps the buffer and rebuilds it only when the writes or the screen size change.
- A flagged draw, or a run of them in painter order, is clipped like this: the target is copied before the draw, and the copy's pixels are put back wherever the mask hides. That works whatever the blend mode. On the CPU this is `ScreenMask::clip_runs`. On the GPU, `GpuMaskRun` emits `Effect::Capture` and then an `Effect::RuleTransition` with a hard border (`MASK_RULE_ALPHA`), so both paths clip the same pixels. The mask is stretched over the target the way a rule image is (so it scales with the UI scale).
- `PictureLayer::mask` clips pictures. `Scene::mask` (a `SceneMask`) clips characters whose `RenderEntity::masked` is set, and clips the map's tile layers when the map flag is on. The host passes no scene mask under a map zoom-in, whose passes draw into separate layers.
- Savestates hold the mask state in an optional `MASKS` section, so states written before it existed load with every flag off.
- Game saves carry the writes and the picture and character flags too ([the screen mask in a save](../reference/formats_saves.md#the-screen-mask-in-a-save)).

## Pictures Attached to Characters (Command 290 Target 1 Type 52)

Command 290 type 52 attaches a picture to the hero, a follower or a map event (`wolf_core::picture::PictureAttachments`, kept in `Pictures` and saved in `.ewstate`). An erase takes the picture off its character, a map transfer takes pictures off the map's events, and loading a Game.exe save replaces them all with the ones it holds (saves of older game versions hold none). Each frame the host places the attached pictures at their characters (`wolf_render::AttachedPictures`). The anchor is the middle of the character's tile bottom, with the screen shake, the character shake and the map zoom applied. Each picture's own position and size are scaled by the map zoom unless its "no map zoom" flag is set.

- Layers `-1`, `0` and `1` are drawn in the character pass, so they are left out of their own picture slot. Layer `-1` is drawn under every character and anchored on the ground. Layers `0` and `1` are drawn just before and just after their character's sprite, lifted with its jump.
- Layer `2` keeps its own slot and drawing order, drawn at its character.

Under a map zoom-in the character pass is drawn into a layer that is zoomed afterwards, so its pictures are placed before that zoom. On the GPU, the character pass draws file pictures and filled `<SQUARE>` windows. Other text and window pictures attached in layers `-1..=1` are not drawn on the GPU yet.

## Diagnostic HUD & Developer Telemetry

An embedded telemetry HUD (`diagnostic_hud/`) renders in-engine developer overlays:
- **Telemetry Pages:** Toggleable via function keys or mouse/touch tabs: Engine Status (<kbd>F1</kbd>, <kbd>F3</kbd>, or <kbd>F8</kbd>), Pictures (<kbd>F7</kbd> on desktop; <kbd>F3</kbd> on web), and Variables (<kbd>F9</kbd>, or <kbd>F4</kbd> on web). Audio and Events tabs are navigated via mouse/touch or <kbd>Tab</kbd> cycling.
- **Live Memory & Cache Metrics:** Displays active picture count, texture cache size in MiB, font glyph cache utilization, audio voice occupancy, and simulation frame time.

---

## Next Steps & Related Documentation

- **Scene Pipeline:** Review the 7-stage painter's algorithm in [Pipeline Data Flow & Tick Sequencing](arch_pipeline.md).
- **Semantics & Transforms:** Understand picture transform and math rules in [Compositing & Picture Transforms](semantics_compositing.md).
- **Platform Abstraction:** See how rendered framebuffers are presented in [wolf-host Abstraction](internals_host.md).
- **Diagnostics HUD Guide:** Explore the [Diagnostics HUD Reference](../reference/diagnostics_hud.md).
- **Overview:** Return to [Codebase Architecture & Internals](../codebase_internals.md).
