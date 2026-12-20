//! Tilemap drawing: 8-column base tileset layout, autotile quarter slicing,
//! viewport culling, and star-attribute pass filtering.

use std::ops::Range;

use wolf_core::collision::{AUTOTILE_ID_BASE, DEFAULT_AUTOTILE_ID, NO_TILE};
use wolf_core::{MapCollision, is_undrawn_tile};
use wolf_parsers::{WolfMap, WolfTileSet};

use crate::camera::{Camera2D, ceil_to_i32, floor_to_i32};
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};
use crate::zoom::ZoomedDraw;

/// Base tileset images are 8 tiles wide.
pub const BASE_TILESET_COLUMNS: u32 = 8;

/// Rows of an autotile image, each one tile tall: outer corner, vertical
/// strip, horizontal strip, inner corner, solid center.
pub const AUTOTILE_ROWS: u32 = 5;

/// Which tiles a layer pass draws, by the tileset's star (★) and triangle (▲)
/// drawn-above attributes ([`WolfTileSet::is_drawn_above_characters`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarFilter {
    /// Ground, walls and low decorations, drawn under characters.
    NonStarOnly,
    /// Roofs, canopies and archways, drawn over characters.
    StarOnly,
    /// Game.exe's tile pass 0: per cell, the
    /// layers from the bottom, up to the first star or triangle tile. A
    /// plain tile above such a tile is left to the later passes.
    GroundPass,
    /// What [`Self::GroundPass`] and [`Self::TriangleChipsOnly`] leave: the
    /// star tiles and every tile above a star in its cell. Same tiles as
    /// [`Self::StarChipsOnly`]; the last pass, after every
    /// character.
    AfterGroundPass,
    /// The star (★) tiles and every tile above a star in its cell: always
    /// drawn over the characters and the triangle tiles.
    StarChipsOnly,
    /// What lies between the ground pass and the first star of a cell: the
    /// triangle (▲) tiles that are not stars and the plain tiles above them.
    /// Drawn with the characters, by row ([`render_layer_rows`]).
    TriangleChipsOnly,
}

/// A map together with the assets needed to draw it.
#[derive(Debug, Clone, Copy)]
pub struct TileMapView<'a> {
    /// The map to draw.
    pub map: &'a WolfMap,
    /// The tileset the map uses.
    pub tileset: &'a WolfTileSet,
    /// The base tileset image, [`BASE_TILESET_COLUMNS`] tiles wide.
    pub texture: &'a Texture,
    /// Autotile images by autotile number - 1, i.e. parallel to the tileset's
    /// `auto_tile_files`. Autotiles without an image are not drawn.
    pub autotile_textures: &'a [Option<Texture>],
    /// Animation frame of every autotile; wraps at each image's frame count.
    pub autotile_frame: u32,
    /// Edge of a tile on the drawn surface, in pixels.
    pub tile_size: u32,
    /// Whether the map wraps horizontally and vertically (its loop setting): on a wrapping axis
    /// the view past the map's edge shows the tiles of the other side
    /// (`tile.rem_euclid(map size)`), not the void.
    pub map_loop: (bool, bool),
}

/// Source rectangle of base tile `base_id` in an 8-column tileset image.
pub fn tile_source_rect(base_id: u32, tile_size: u32) -> Rect {
    let col = base_id % BASE_TILESET_COLUMNS;
    let row = base_id / BASE_TILESET_COLUMNS;
    Rect::new(
        col.saturating_mul(tile_size),
        row.saturating_mul(tile_size),
        tile_size,
        tile_size,
    )
}

/// Draws autotile `raw` (`AUTOTILE_ID_BASE * n + pattern`) from its image
/// `texture` with its top-left at `(screen_x, screen_y)`.
///
/// The image holds [`AUTOTILE_ROWS`] rows of one tile each, and one column
/// per animation frame. The four decimal digits of the pattern pick, for the
/// top-left, top-right, bottom-left and bottom-right quarter in that order,
/// the row that quarter is cut from (digits above 4 read as 4). Each quarter
/// keeps its own position within the tile.
pub fn render_autotile(
    dest: &mut FrameBuffer,
    texture: &Texture,
    raw: u32,
    screen_x: i32,
    screen_y: i32,
    tile_size: u32,
    frame_index: u32,
) {
    let half = tile_size / 2;
    let offset = i32::try_from(half).unwrap_or(i32::MAX);
    let Some(quarters) = autotile_quarters(texture, raw, tile_size, frame_index) else {
        return;
    };
    for (source, qx, qy) in quarters {
        let dx = if qx == 0 { 0 } else { offset };
        let dy = if qy == 0 { 0 } else { offset };
        texture.blit_rect(
            dest,
            screen_x.saturating_add(dx),
            screen_y.saturating_add(dy),
            source,
        );
    }
}

/// The four quarters of the autotile `raw` in `texture`, top-left first: the source rectangle
/// and the quarter's offset `(qx, qy)` inside the tile; `None` when the tile is too small to
/// have quarters.
fn autotile_quarters(
    texture: &Texture,
    raw: u32,
    tile_size: u32,
    frame_index: u32,
) -> Option<[(Rect, u32, u32); 4]> {
    let half = tile_size / 2;
    if half == 0 {
        return None;
    }
    let pattern = raw % AUTOTILE_ID_BASE;
    let row = |divisor: u32| ((pattern / divisor) % 10).min(AUTOTILE_ROWS - 1);
    let frames = (texture.width / tile_size).max(1);
    let frame_x = (frame_index % frames).saturating_mul(tile_size);
    let quarter = |divisor: u32, qx: u32, qy: u32| {
        let source = Rect::new(
            frame_x.saturating_add(qx),
            row(divisor).saturating_mul(tile_size).saturating_add(qy),
            half,
            half,
        );
        (source, qx, qy)
    };
    Some([
        quarter(1000, 0, 0),    // top-left
        quarter(100, half, 0),  // top-right
        quarter(10, 0, half),   // bottom-left
        quarter(1, half, half), // bottom-right
    ])
}

/// True when the four quarters of the autotile `raw` are fully opaque and cover the whole tile,
/// so that nothing drawn under it shows.
fn autotile_covers_tile_opaquely(
    texture: &Texture,
    raw: u32,
    tile_size: u32,
    frame_index: u32,
) -> bool {
    // With an odd size the quarters leave the last row and column uncovered.
    if tile_size == 0 || !tile_size.is_multiple_of(2) {
        return false;
    }
    autotile_quarters(texture, raw, tile_size, frame_index).is_some_and(|quarters| {
        quarters
            .iter()
            .all(|&(source, _, _)| texture.is_rect_opaque(source))
    })
}

/// Column and row ranges of the tiles that intersect the camera's viewport,
/// clipped to a `map_width` x `map_height` tile map.
pub fn visible_tiles(
    camera: &Camera2D,
    tile_size: u32,
    map_width: u32,
    map_height: u32,
) -> (Range<u32>, Range<u32>) {
    let tile = tile_size as f32;
    let axis = |pos: f32, viewport: u32, len: u32| {
        let first = clamp_to_u32(floor_to_i32(pos / tile)).min(len);
        let end = clamp_to_u32(ceil_to_i32((pos + viewport as f32) / tile)).min(len);
        first..end.max(first)
    };
    (
        axis(camera.x, camera.viewport_width, map_width),
        axis(camera.y, camera.viewport_height, map_height),
    )
}

/// The columns and rows of the tiles that intersect the camera's viewport, as positions on an
/// endless map: clipped to the `map_width` x `map_height` tile map on an axis that does not wrap,
/// and left as they are (negative, or past the map, a wrapped tile each) on one that does
/// (`loops`). A wrapping axis spans at most the viewport's tiles plus one.
pub(crate) fn visible_span(
    camera: &Camera2D,
    tile_size: u32,
    (map_width, map_height): (u32, u32),
    loops: (bool, bool),
) -> (Range<i32>, Range<i32>) {
    let tile = tile_size as f32;
    let axis = |pos: f32, viewport: u32, len: u32, wraps: bool| {
        if !wraps {
            let first = clamp_to_u32(floor_to_i32(pos / tile)).min(len);
            let end = clamp_to_u32(ceil_to_i32((pos + viewport as f32) / tile))
                .min(len)
                .max(first);
            let to_i32 = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
            return to_i32(first)..to_i32(end);
        }
        if len == 0 || tile_size == 0 {
            return 0..0;
        }
        let first = floor_to_i32(pos / tile);
        let most = i32::try_from(viewport.div_ceil(tile_size))
            .unwrap_or(i32::MAX)
            .saturating_add(1);
        let end =
            ceil_to_i32((pos + viewport as f32) / tile).clamp(first, first.saturating_add(most));
        first..end
    };
    (
        axis(camera.x, camera.viewport_width, map_width, loops.0),
        axis(camera.y, camera.viewport_height, map_height, loops.1),
    )
}

/// `n`, a column or row of [`visible_span`], as the map's own: wrapped into `0..len` on a
/// wrapping axis, as it is (already inside the map) on the other.
fn wrap_index(n: i32, len: u32, wraps: bool) -> usize {
    let index = if wraps {
        n.rem_euclid(i32::try_from(len).unwrap_or(i32::MAX).max(1))
    } else {
        n
    };
    usize::try_from(index).unwrap_or(0)
}

/// Draws the tiles of `layer_index` that pass `filter` and intersect the viewport.
///
/// Cells that draw nothing ([`is_undrawn_tile`]) are skipped, and so is
/// [`DEFAULT_AUTOTILE_ID`] on every layer including the ground; an omitted
/// grid draws nothing on any layer. Autotiles are sliced by [`render_autotile`],
/// and skipped when their image is missing. In the non-star pass of the
/// ground layer, base tile 0 is drawn under each autotile that has an image.
pub fn render_layer(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    view: &TileMapView<'_>,
    layer_index: usize,
    filter: StarFilter,
) {
    render_layer_rows(dest, camera, view, layer_index, filter, None);
}

/// [`render_layer`] limited to the map rows in `only_rows` (all the
/// visible rows for `None`).
pub fn render_layer_rows(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    view: &TileMapView<'_>,
    layer_index: usize,
    filter: StarFilter,
    only_rows: Option<Range<u32>>,
) {
    let only_rows = only_rows.map(|rows| {
        let to_i32 = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        to_i32(rows.start)..to_i32(rows.end)
    });
    render_layer_rows_zoomed(dest, camera, view, layer_index, filter, only_rows, None);
}

/// [`render_layer_rows`] under a map zoom out drawn directly: the tiles of the unzoomed view the
/// zoomed screen shows ([`ZoomedDraw::culling_camera`]) are drawn, each quarter between its
/// zoomed edges. `None` draws the map as it is. `only_rows` are rows of [`visible_span`] (past
/// the map's edge on a wrapping axis).
pub(crate) fn render_layer_rows_zoomed(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    view: &TileMapView<'_>,
    layer_index: usize,
    filter: StarFilter,
    only_rows: Option<Range<i32>>,
    zoom: Option<&ZoomedDraw>,
) {
    let culling = zoom.map(|zoom| zoom.culling_camera(camera));
    let pass = LayerPass {
        layer_index,
        filter,
        only_rows,
        culling: culling.as_ref(),
    };
    walk_layer(camera, view, &pass, |blit| {
        blit_tile(dest, blit.texture, blit.src, blit.at, zoom);
    });
}

/// One tile drawn by a layer pass: the `src` region of `texture` with its top-left at the
/// camera-relative `at` (a base tile, base tile 0 under an autotile, or an autotile quarter).
#[derive(Debug, Clone, Copy)]
pub(crate) struct TileBlit<'a> {
    pub(crate) texture: &'a Texture,
    pub(crate) src: Rect,
    pub(crate) at: (i32, i32),
    /// The same corner in world pixels, for a draw that keeps the camera's sub-pixel fraction.
    pub(crate) world: (f32, f32),
}

/// Which tiles of a layer a pass draws: the layer, its star filter, the map rows (all the visible
/// ones for `None`; rows of [`visible_span`], past the map's edge on a wrapping axis), and the
/// camera that culls them when it is not the drawing camera (a map
/// zoom out drawn directly).
pub(crate) struct LayerPass<'c> {
    pub(crate) layer_index: usize,
    pub(crate) filter: StarFilter,
    pub(crate) only_rows: Option<Range<i32>>,
    pub(crate) culling: Option<&'c Camera2D>,
}

/// Hands `emit` the tiles of `pass`, in drawing order: the one tile walk the CPU rasterizer and
/// the GPU batcher share, so both draw the same tiles in the same order.
pub(crate) fn walk_layer<'a>(
    camera: &Camera2D,
    view: &TileMapView<'a>,
    pass: &LayerPass<'_>,
    mut emit: impl FnMut(TileBlit<'a>),
) {
    let (map, tile_size, layer_index) = (view.map, view.tile_size, pass.layer_index);
    if layer_index >= map.layer_count as usize || tile_size == 0 {
        return;
    }
    let Some(layer_start) = (map.width as usize)
        .checked_mul(map.height as usize)
        .and_then(|stride| stride.checked_mul(layer_index))
    else {
        return;
    };

    // Nothing to draw: an omitted grid has no tiles on any layer, and a set without star or
    // triangle tiles has no tile for those passes.
    if pass_draws_nothing(view, pass.filter) {
        return;
    }
    // Base tile 0 shows through the autotiles of the ground layer, unless it is transparent.
    let ground_source = tile_source_rect(0, tile_size);
    let need_ground_under_autotile = layer_index == 0
        && matches!(
            pass.filter,
            StarFilter::NonStarOnly | StarFilter::GroundPass
        )
        && !view.texture.is_rect_transparent(ground_source);

    let loops = view.map_loop;
    let (cols, rows) = visible_span(
        pass.culling.unwrap_or(camera),
        tile_size,
        (map.width, map.height),
        loops,
    );
    for row in rows {
        if pass
            .only_rows
            .as_ref()
            .is_some_and(|only| !only.contains(&row))
        {
            continue;
        }
        // On a wrapping axis the tile past the edge is the other side's.
        let map_row = wrap_index(row, map.height, loops.1);
        for col in cols.clone() {
            let map_col = wrap_index(col, map.width, loops.0);
            let cell = map_row * map.width as usize + map_col;
            let raw = raw_tile(map, layer_index, layer_start + cell);
            if raw == DEFAULT_AUTOTILE_ID || is_undrawn_tile(raw, layer_index) {
                continue;
            }
            let slot = MapCollision::tile_slot(raw);
            if !pass_accepts(view, pass.filter, (layer_index, cell), slot) {
                continue;
            }

            let world_x = col as f32 * tile_size as f32;
            let world_y = row as f32 * tile_size as f32;
            let screen = camera.world_to_screen(world_x, world_y);
            let corner = (screen, (world_x, world_y));
            if raw >= AUTOTILE_ID_BASE {
                let ground = need_ground_under_autotile.then_some(ground_source);
                autotile_cell_blits(view, (raw, slot), corner, ground, &mut emit);
            } else {
                let src = tile_source_rect(raw, tile_size);
                emit(TileBlit {
                    texture: view.texture,
                    src,
                    at: screen,
                    world: (world_x, world_y),
                });
            }
        }
    }
}

/// Whether a pass with `filter` has nothing to draw: an omitted grid has no tiles on any
/// layer, and a set without star or triangle tiles has no tile for those passes.
fn pass_draws_nothing(view: &TileMapView<'_>, filter: StarFilter) -> bool {
    let tileset = view.tileset;
    match filter {
        _ if view.map.tiles.is_empty() => true,
        StarFilter::StarChipsOnly => !tileset.has_star_tiles(),
        StarFilter::TriangleChipsOnly => !tileset.has_triangle_tiles(),
        StarFilter::StarOnly => !tileset.has_star_tiles() && !tileset.has_triangle_tiles(),
        _ => false,
    }
}

/// Whether the pass with `filter` draws the tile of chip `slot` at `cell` of layer
/// `layer_index`.
fn pass_accepts(
    view: &TileMapView<'_>,
    filter: StarFilter,
    (layer_index, cell): (usize, usize),
    slot: usize,
) -> bool {
    let above = view.tileset.is_drawn_above_characters(slot);
    match filter {
        StarFilter::NonStarOnly => !above,
        StarFilter::StarOnly => above,
        StarFilter::GroundPass => !above && !stopped_below(view, layer_index, cell),
        StarFilter::AfterGroundPass | StarFilter::StarChipsOnly => {
            view.tileset.is_star_above(slot)
                || tile_below(view, layer_index, cell, |slot| {
                    view.tileset.is_star_above(slot)
                })
        }
        StarFilter::TriangleChipsOnly => {
            let star_at_or_below = view.tileset.is_star_above(slot)
                || tile_below(view, layer_index, cell, |slot| {
                    view.tileset.is_star_above(slot)
                });
            !star_at_or_below
                && (view.tileset.is_triangle_above(slot)
                    || tile_below(view, layer_index, cell, |slot| {
                        view.tileset.is_triangle_above(slot)
                    }))
        }
    }
}

/// The tiles of the autotile `raw` (chip `slot`) at the camera-relative `screen` (`world` in the
/// map's own pixels): on the ground
/// (`ground`, the base tile's source), base tile 0 where it shows through its transparent pixels,
/// then its four quarters ([`render_autotile`]'s).
fn autotile_cell_blits<'a>(
    view: &TileMapView<'a>,
    (raw, slot): (u32, usize),
    (screen, world): ((i32, i32), (f32, f32)),
    ground: Option<Rect>,
    emit: &mut impl FnMut(TileBlit<'a>),
) {
    let tile_size = view.tile_size;
    // Autotile slots are 1-based; their images are 0-based.
    let Some(texture) = slot
        .checked_sub(1)
        .and_then(|index| view.autotile_textures.get(index))
        .and_then(Option::as_ref)
    else {
        return;
    };
    if let Some(ground_source) = ground
        && !autotile_covers_tile_opaquely(texture, raw, tile_size, view.autotile_frame)
    {
        emit(TileBlit {
            texture: view.texture,
            src: ground_source,
            at: screen,
            world,
        });
    }
    let offset = i32::try_from(tile_size / 2).unwrap_or(i32::MAX);
    let Some(quarters) = autotile_quarters(texture, raw, tile_size, view.autotile_frame) else {
        return;
    };
    for (src, qx, qy) in quarters {
        let dx = if qx == 0 { 0 } else { offset };
        let dy = if qy == 0 { 0 } else { offset };
        emit(TileBlit {
            texture,
            src,
            at: (screen.0.saturating_add(dx), screen.1.saturating_add(dy)),
            world: (world.0 + qx as f32, world.1 + qy as f32),
        });
    }
}

/// Draws the `src` region of `texture` with its top-left corner at the camera-relative `at`: as it
/// is, or between its zoomed edges under a map zoom out.
fn blit_tile(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    at: (i32, i32),
    zoom: Option<&ZoomedDraw>,
) {
    match zoom {
        Some(zoom) => zoom.blit_tile(dest, texture, src, at),
        None => texture.blit_rect(dest, at.0, at.1, src),
    }
}

/// The raw tile at `index` (layer offset plus cell) of `layer`; an omitted
/// grid has no tile ([`NO_TILE`]) on any layer.
fn raw_tile(map: &WolfMap, _layer: usize, index: usize) -> u32 {
    if map.tiles.is_empty() {
        NO_TILE
    } else {
        map.tiles.get(index).copied().unwrap_or(NO_TILE)
    }
}

/// True when a layer below `layer` holds at `cell` a tile whose chip slot satisfies `matches`.
fn tile_below(
    view: &TileMapView<'_>,
    layer: usize,
    cell: usize,
    matches: impl Fn(usize) -> bool,
) -> bool {
    let map = view.map;
    let stride = map.width as usize * map.height as usize;
    (0..layer).any(|below| {
        let raw = raw_tile(map, below, below * stride + cell);
        !is_undrawn_tile(raw, below) && matches(MapCollision::tile_slot(raw))
    })
}

/// True when a layer below `layer` holds a star or triangle tile at `cell`,
/// which ends the cell's walk in [`StarFilter::GroundPass`].
fn stopped_below(view: &TileMapView<'_>, layer: usize, cell: usize) -> bool {
    tile_below(view, layer, cell, |slot| {
        view.tileset.is_drawn_above_characters(slot)
    })
}

fn clamp_to_u32(value: i32) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests;
