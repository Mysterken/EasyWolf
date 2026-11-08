# wolf-render

The software renderer and its building blocks: tile maps, sprites, pictures, text and the final
frame buffer. It draws into memory and knows nothing about windows or GPUs; the front ends upload
or present the frame.

## Layout

- `framebuffer`, `color`, `tone`, `camera`, `zoom`: the target and its transforms.
- `tilemap`, `sprite`, `entity`, `scene`, `fog`, `panorama`: the world.
- `picture/` draws the game's pictures: `blit` (textures), `shape` (rectangles, lines, fills),
  `text` (string pictures), `window` (window skin frames). `mod.rs` holds the shared transform
  and ordering.
- `font`, `font_engine`, `text_layout`, `bitmap_strike`, `cff2_glyphs`, `lazy_face`: text.
- `dialog`, `overlay`, `diagnostic_hud`, `debug_overlay`, `tap_ring`: interface layers.
- `transition`: screen transitions.

## Features

- `mem-stats` adds byte accounting of the caches.

## Tests

`cargo test -p wolf-render`.
