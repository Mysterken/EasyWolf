# Compositing & Picture Transforms

Detailed mechanics of the 7-layer picture stack, affine transforms, blend modes, and color tones.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#picture-slot-architecture--ver-2-stack">Picture Slot Architecture (Ver 2 Stack)</a></li>
    <li><a href="#affine-transforms-and-anchor-points">Affine Transforms and Anchor Points</a></li>
    <li><a href="#blend-modes-and-rasterization">Blend Modes and Rasterization</a></li>
    <li><a href="#color-tones-and-screen-flashes">Color Tones and Screen Flashes</a></li>
    <li><a href="#picture-movement-and-interpolation">Picture Movement and Interpolation</a></li>
  </ul>
</details>

## Picture Slot Architecture (Ver 2 Stack)

In WOLF RPG Editor "Picture Behavior Ver 2", pictures are not limited to 1,000 slots. Picture IDs are signed 32-bit integers (`i32`), partitioned into 7 distinct rendering layers defined in `PictureSlot`.

The compositor evaluates layers in ascending order (from background horizon to foreground UI); higher layers draw on top of lower layers:

| Layer | `PictureSlot` Enum | Picture ID Range | Visual Stacking & Occlusion | Screen Tone Tint |
| :---: | :--- | :--- | :--- | :---: |
| **1** | `AfterWindows` | `>= 100,000` | **Topmost UI Layer:** Drawn over dialogue message windows, choice menus, and HUDs. | **No** (Immune) |
| **2** | `AfterScene` | `0 .. 99,999` | **Screen-Space Layer:** Rendered over map fog; unaffected by screen tint tones. | **No** (Immune) |
| **3** | `AboveStars` | `-99,999 .. -1` | Over star (★) passability tiles, beneath map fog and screen tone pass. | **Yes** (Tinted) |
| **4** | `AboveCharacters` | `-199,999 .. -100,000` | Over characters and triangle (▲) tiles, under star tiles. | **Yes** (Tinted) |
| **5** | `AboveBaseTiles` | `-299,999 .. -200,000` | Over base tile layers, under characters and triangle tiles. | **Yes** (Tinted) |
| **6** | `AbovePanorama` | `-399,999 .. -300,000` | Above panorama graphic, beneath base tile layers (Layer 0). | **Yes** (Tinted) |
| **7** | `UnderneathAll` | `<= -400,000` | **Bottommost Layer:** Under every map element, including the panorama. | **Yes** (Tinted) |

*(Legacy "Picture Behavior Ver 1" titles partition scene pictures into two slots based on ID thresholds: `BehindGround` for IDs `< -99,999`, `OverGround` for IDs `-99,999 .. -1` rendered after tile pass 0 which composites non-star, non-triangle chips across all layers, `AfterScene` for IDs `0 .. 99,999`, and `AfterWindows` for IDs `>= 100,000`).

## Affine Transforms and Anchor Points

Each picture instance defines transform properties:
- **Anchor Point (`Anchor`):** Mapped from Command 150 header bits 12..16 (`Anchor`): `TopLeft` (0), `Center` (1), `BottomLeft` (2), `TopRight` (3), `BottomRight` (4), `TopCenter` (5), and `BottomCenter` (6). Text pictures and dialogue cards typically use `TopLeft`; rotating sprites use `Center`. Text pictures without a `\c[n]` code are drawn in row 0 of the game's "Text Colors" (white when the game has none).
- **Position `(X, Y)`:** Screen coordinates or map coordinates when `link_to_scroll` is active. Command 124 readbacks of `X`, `Y` (fields `0`/`1`) and free-transform corners (`13..=20`) subtract the map camera when `link_to_scroll` is enabled (while keeping `-1` when no free transform is set).
- **Scaling & Texture Filtering:** Independent horizontal (`ScaleX`) and vertical (`ScaleY`) percentages, supporting negative scale values for axis mirroring. A mirrored picture is mirrored about its anchor point: the box stands on the other side of the point (a bottom-right picture at `x` with `ScaleX = -100` fills `x..x + width`), and a size under one pixel draws nothing. Stretched file pictures follow the game's bilinear setting (`settings_bytes[18]`), unless shown while System Variable `123` (`9000123`) is `1`, which pins that picture to nearest-neighbor scaling across subsequent moves; map zoom filtering follows System Variable `122` (`9000122`, default `0` nearest, `1` bilinear).
- **Rotation:** Rotation angle in **tenths of a degree clockwise** ($0.1^\circ$ units, where $3600 = 360.0^\circ$ is a full turn), or 4-corner quad pin arrays (`Corners = [(i32, i32); 4]`) ordered as: index 0: Top-Left, index 1: Top-Right, index 2: Bottom-Left, index 3: Bottom-Right.

## Blend Modes and Rasterization

Command 150 (Picture Operation) specifies compositing blend modes via header bits 8..12 (`BlendMode`). All modes evaluate alpha weighting $w = \frac{C_{\text{src}} \times \alpha}{255}$:

- **`0: Normal`:** Standard linear alpha compositing:
  $$C_{\text{final}} = \left\lfloor\frac{C_{\text{src}} \times \alpha + C_{\text{dst}} \times (255 - \alpha)}{255}\right\rfloor$$
- **`1: Add`:** Additive color blending scaled by source alpha (spells, glowing particles):
  $$C_{\text{final}} = \min(255, C_{\text{dst}} + w)$$
- **`2: Subtract`:** Subtractive color blending scaled by source alpha (shadows, inverted lighting):
  $$C_{\text{final}} = \max(0, C_{\text{dst}} - w)$$
- **`3: Multiply`:** Multiplicative color blending with source alpha modulation:
  $$C_{\text{final}} = \left\lfloor \frac{C_{\text{dst}} \times (255 - \alpha + w)}{255} \right\rfloor$$

*(Passing `0xF` in the opcode header retains the picture's existing blend mode without modification).*

## Color Tones and Screen Flashes

### Color Tone Offsets

Color tone adjustments modify RGB color channels individually without altering alpha transparency:

$$C_{\text{final}} = \frac{C_{\text{src}} \times (255 + \text{offset})}{255}$$

clamped to $[0, 255]$. Positive offsets tint towards bright primary colors; negative offsets darken towards black. In accordance with the layer stack, layers 1 and 2 (`AfterWindows` and `AfterScene`) are immune to screen tone tinting.

### Screen Flashes

Command 151 (bit 24) triggers whole-screen color flashes applied over the rendered scene and picture stack before dialogue message windows:

$$C_{\text{final}} = \left\lfloor\frac{C_{\text{flash}} \times \alpha + C_{\text{dst}} \times (255 - \alpha)}{255}\right\rfloor$$

where $\alpha$ attenuates each tick according to the flash decay duration.

## Picture Movement and Interpolation

When `Move Picture` is called with duration $N > 0$ ticks, position, scale, opacity, and rotation advance incrementally each tick. In accordance with `Game.exe` semantics, **a picture move initiated in the current tick executes its first progress step in that exact same tick** during Phase 6 of the simulation cycle.

---

## Next Steps & Related Documentation

- **Interactive Visualizer:** Explore the 3D-perspective layer breakdown in the [7-Slot Picture Layer Visualizer](internals_render.html#picture-stack-widget).
- **Rasterizer Engine:** See how CPU framebuffers and quad pinning are implemented in [wolf-render Architecture](internals_render.md).
- **Audio Synchronization:** Read how audio loop tags coordinate with visual transitions in [Audio Loop Tags & MIDI Synthesis](semantics_audio.md).
- **Command Dispatch:** Follow [Implementing VM Opcodes](../guides/contrib_opcodes.md) for Command 150 (Picture) and Command 162 (Transitions).
