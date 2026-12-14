//! The characters of a map zoom on the GPU, as the CPU draws them
//! ([`crate::entity::draw_entity_zoomed`]): the shadow and the graphic each move by
//! `p + trunc((p - center) * (zoom - 100) / 100)` and scale by `zoom / 100`.
//!
//! The CPU draws the graphic at its own size first (its opacity, its tint and, on a square tile,
//! its half-opacity feet) and stretches that image. Opacity and tint act on each texel alone,
//! so a nearest stretch of the image is a stretch of the sheet's frame drawn with them, one quad.
//! A bilinear stretch mixes taps already painted ([`Filter::BilinearToned`]), as the CPU's image
//! holds them: brightness above 255 clamps each texel before the mix. The feet on a square tile
//! are the frame's bottom rows at another opacity ([`RowBand`]): each texel takes its row's
//! opacity as it is read, so a bilinear tap pair across the band's edge mixes the two, as the
//! CPU's image does.

use super::*;
use crate::entity::{EntityGraphic, shadow_opacity, shadow_placement};
use crate::sprite::{sheet_frame_blits, sheet_layers};
use crate::tilemap::tile_source_rect;

/// A band of a character's frame drawn at its own opacity: its rows (relative to the frame's
/// top) and the opacity.
#[derive(Debug, Clone)]
struct Band {
    rows: Range<u32>,
    opacity: u8,
}

impl<'a> SceneQuads<'_, 'a> {
    /// One entity under the map zoom-out `zoom`: its shadow, then its graphic.
    pub(super) fn entity_zoomed(
        &mut self,
        camera: &Camera2D,
        entity: &RenderEntity<'a>,
        (tileset, tile_size): (&'a Texture, u32),
        zoom: &ZoomedDraw,
    ) {
        let bilinear = zoom.bilinear();
        if let Some((sheet, cell, rect)) = shadow_placement(camera, entity, tile_size) {
            let size = (
                u32::try_from(rect.2 - rect.0).unwrap_or(0),
                u32::try_from(rect.3 - rect.1).unwrap_or(0),
            );
            let rect = zoom.sprite_rect((rect.0, rect.1), size);
            let paint = Paint::with_opacity(shadow_opacity(entity));
            self.stretch_to((sheet, cell), rect, paint, bilinear);
        }
        match entity.graphic {
            EntityGraphic::Sheet { .. } => {
                sheet_layers(camera, entity, tile_size, |texture, frame, at| {
                    let mut bands = Vec::with_capacity(2);
                    frame_bands(frame, entity, tile_size, &mut bands);
                    let rect = zoom.sprite_rect(at, (frame.width, frame.height));
                    self.banded_image(
                        (texture, frame),
                        rect,
                        (&bands, entity.tint, entity.blend),
                        bilinear,
                    );
                });
            }
            EntityGraphic::Tile(tile_id) => {
                let at = camera.world_to_screen(entity.world_x, entity.world_y - entity.lift);
                let src = tile_source_rect(tile_id, tile_size);
                let rect = zoom.sprite_rect(at, (tile_size, tile_size));
                let mut paint = Paint::toned(entity.opacity, entity.tint);
                paint.blend = entity.blend;
                self.stretch_filtered((tileset, src), rect, paint, (image_filter(bilinear), None));
            }
        }
    }

    /// The `frame` of `texture` stretched over `rect`, toned by `tint`, each of its `bands` at
    /// its opacity: the bottom band as the quad's [`RowBand`]. The quad combines with what is
    /// under it by `blend`.
    fn banded_image(
        &mut self,
        (texture, frame): (&'a Texture, Rect),
        rect: Rect4,
        (bands, tint, blend): (&[Band], [i32; 3], BlendMode),
        bilinear: bool,
    ) {
        let filter = image_filter(bilinear);
        let Some((mut paint, band)) = banded_paint(bands, tint) else {
            return;
        };
        paint.blend = blend;
        self.stretch_filtered((texture, frame), rect, paint, (filter, band));
    }

    /// [`Self::entity`] at the display's resolution, zoomed or not: the shadow and the graphic,
    /// each one box at its exact place. The offsets within a character (anchor, shadow shrink)
    /// stay whole game pixels; only where it stands keeps its fraction.
    pub(super) fn entity_subpixel(
        &mut self,
        camera: &Camera2D,
        entity: &RenderEntity<'a>,
        (tileset, tile_size): (&'a Texture, u32),
        transform: SceneTransform,
    ) {
        // A camera standing on the point draws the offsets from it in whole pixels.
        let standing = |x: f32, y: f32| Camera2D {
            x,
            y,
            ..camera.clone()
        };
        let ground = standing(entity.world_x, entity.world_y);
        if let Some((sheet, cell, (x1, y1, x2, y2))) = shadow_placement(&ground, entity, tile_size)
        {
            let (x, y) = camera.world_to_screen_f32(entity.world_x, entity.world_y);
            let corners = (
                (x + x1 as f32, y + y1 as f32),
                (x + x2 as f32, y + y2 as f32),
            );
            let corners = self.zoomed_box(corners);
            let paint = Paint::with_opacity(shadow_opacity(entity));
            self.float_box((sheet, cell), corners, (transform, None), paint);
        }
        let lifted = entity.world_y - entity.lift;
        let (x, y) = camera.world_to_screen_f32(entity.world_x, lifted);
        match entity.graphic {
            EntityGraphic::Sheet { .. } => {
                let raised = standing(entity.world_x, lifted);
                sheet_layers(&raised, entity, tile_size, |texture, frame, at| {
                    let mut bands = Vec::with_capacity(2);
                    frame_bands(frame, entity, tile_size, &mut bands);
                    let Some((mut paint, band)) = banded_paint(&bands, entity.tint) else {
                        return;
                    };
                    paint.blend = entity.blend;
                    let (left, top) = (x + at.0 as f32, y + at.1 as f32);
                    let far = (left + frame.width as f32, top + frame.height as f32);
                    let corners = self.zoomed_box(((left, top), far));
                    self.float_box((texture, frame), corners, (transform, band), paint);
                });
            }
            EntityGraphic::Tile(tile_id) => {
                let src = tile_source_rect(tile_id, tile_size);
                let mut paint = Paint::toned(entity.opacity, entity.tint);
                paint.blend = entity.blend;
                let far = (x + tile_size as f32, y + tile_size as f32);
                let corners = self.zoomed_box(((x, y), far));
                self.float_box((tileset, src), corners, (transform, None), paint);
            }
        }
    }
}

/// The bands `frame` is drawn in ([`sheet_frame_blits`]), appended to `bands`.
fn frame_bands(frame: Rect, entity: &RenderEntity<'_>, tile_size: u32, bands: &mut Vec<Band>) {
    sheet_frame_blits(frame, (0, 0), entity, tile_size, |src, (_, y), opacity| {
        let top = u32::try_from(y).unwrap_or(0);
        bands.push(Band {
            rows: top..top.saturating_add(src.height),
            opacity,
        });
    });
}

/// One quad's paint and row band for the `bands` of a frame toned by `tint`: the bottom band as
/// the [`RowBand`]. `None` without a band.
fn banded_paint(bands: &[Band], tint: [i32; 3]) -> Option<(Paint, Option<RowBand>)> {
    let (first, band) = match bands {
        [only] => (only, None),
        [upper, lower, ..] => {
            let band = RowBand {
                from_row: lower.rows.start,
                opacity: lower.opacity,
            };
            (upper, Some(band))
        }
        [] => return None,
    };
    Some((Paint::toned(first.opacity, tint), band))
}

/// How a character's image is stretched: the CPU paints it at its own size first, so a bilinear
/// stretch mixes painted taps ([`Filter::BilinearToned`]).
const fn image_filter(bilinear: bool) -> Filter {
    if bilinear {
        Filter::BilinearToned
    } else {
        Filter::Nearest
    }
}
