//! A picture layer as GPU quads: the same order, placement and shape decisions as
//! the CPU draw ([`PictureLayer::draw`], [`file_picture_shape`]), so a file picture lands where
//! the CPU puts it, with the same cell, transform, filter and paint.

use std::sync::LazyLock;

use wolf_core::picture::{BlendMode, Picture, PictureSource};

use super::blit::rotated_corners;
use super::shape::{Shape as WindowShape, shape as shape_of};
use super::{
    FileShape, PictureBakes, PictureLayer, PictureSlot, Placed, file_picture_shape, misses_frame,
    window_box,
};
use crate::color::Color;
use crate::gpu::{DrawList, Filter, Paint, Quad, QuadPlacement, Shape, TextureKey};
use crate::screen_mask::GpuMaskRun;
use crate::texture::{Rect, Texture};

/// The one white texel a filled `<SQUARE>` window is a quad of, and its key.
static WHITE_TEXEL: LazyLock<(Texture, TextureKey)> = LazyLock::new(|| {
    let texture = Texture::from_rgba(1, 1, vec![Color::WHITE]).unwrap_or_default();
    let key = TextureKey::of_texture(&texture);
    (texture, key)
});

/// Whether `picture` is a window of a filled `<SQUARE>`: a white rectangle the window's size.
pub(super) fn is_filled_square(picture: &Picture) -> bool {
    matches!(
        &picture.source,
        PictureSource::Window { file, .. }
            if shape_of(file) == Some(WindowShape::Square { filled: true })
    )
}

impl<'a> PictureLayer<'a> {
    /// [`Self::gpu_quads`] for a frame drawn at the display's resolution: the pictures are laid
    /// out in game pixels as ever and put on the target by `placement`, whose shift only the
    /// pictures that scroll with the map take. A picture set to nearest pixel, or drawn at its
    /// own size where it needs no shift, keeps the nearest texel.
    pub fn gpu_quads_scaled(
        &self,
        list: &mut DrawList<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
        placement: QuadPlacement,
    ) -> Vec<i32> {
        list.placed(Some(placement), |list| {
            self.gpu_quads(list, slot, frame, keys)
        })
    }

    /// [`Self::gpu_quads_baked`] placed as [`Self::gpu_quads_scaled`] places.
    pub fn gpu_quads_baked_scaled(
        &self,
        list: &mut DrawList<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
        (bakes, placement): (&'a PictureBakes, QuadPlacement),
    ) {
        list.placed(Some(placement), |list| {
            self.gpu_quads_baked(list, slot, frame, keys, bakes);
        });
    }

    /// Appends the pictures of `slot` to `list` as quads, in drawing order, for a `frame`-sized
    /// target. `keys` names each file picture's texture for the atlas (by file name and load
    /// generation, or [`TextureKey::of_texture`]); a filtered picture's image comes with its own
    /// key from [`Self::filtered`].
    ///
    /// File pictures become quads: stretched and mirrored ones exact axis quads (bilinear when
    /// [`Self::bilinear`] is set, the picture is not [`Picture::nearest_scaling`] and the stretch
    /// changes the cell's size), rotated and
    /// free-transform ones affine quads. Text and window pictures are not translated yet: their
    /// IDs are returned, in drawing order, for the host to draw on the CPU (a layer texture),
    /// with those of filtered pictures whose image [`Self::filtered`] does not hold.
    pub fn gpu_quads(
        &self,
        list: &mut DrawList<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
    ) -> Vec<i32> {
        let mut left = Vec::new();
        let mut run = GpuMaskRun::new(self.mask);
        self.for_each_in_order(slot, |id, picture| {
            run.before(list, picture.mask_enabled);
            if !self.file_quad(list, picture, frame, keys) {
                left.push(id);
            }
        });
        run.finish(list);
        left
    }

    /// Appends `placed` (pictures placed at a character in the character pass,
    /// [`crate::AttachedPictures`]) as quads in their order, clipped by the mask as
    /// [`Self::gpu_quads`] clips. File pictures and filled `<SQUARE>` windows are drawn; other text
    /// and window pictures are not translated here and are left out.
    pub fn gpu_placed(
        &self,
        list: &mut DrawList<'a>,
        placed: &'a [(i32, Picture)],
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
    ) {
        let mut run = GpuMaskRun::new(self.mask);
        for (_, picture) in placed {
            run.before(list, picture.mask_enabled);
            // Placed at a character from the camera, so it moves with the map.
            place_picture(list, picture, true);
            if !self.file_quad_placed(list, picture, frame, keys) {
                self.square_quad(list, picture, frame);
            }
        }
        run.finish(list);
    }

    /// [`Self::gpu_placed`] placed as [`Self::gpu_quads_scaled`] places, every picture moving
    /// with the map.
    pub fn gpu_placed_scaled(
        &self,
        list: &mut DrawList<'a>,
        placed: &'a [(i32, Picture)],
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
        placement: QuadPlacement,
    ) {
        list.placed(Some(placement), |list| {
            self.gpu_placed(list, placed, frame, keys);
        });
    }

    /// Appends `picture`'s quad when it is a window of a filled `<SQUARE>` (`false` for any other
    /// picture): the white texel stretched over the window's box with the picture's paint, as
    /// the CPU fills that box with the paint's color. Nothing to draw is still `true`.
    pub(super) fn square_quad(
        &self,
        list: &mut DrawList<'a>,
        picture: &'a Picture,
        frame: (u32, u32),
    ) -> bool {
        let PictureSource::Window { width, height, .. } = &picture.source else {
            return false;
        };
        if !is_filled_square(picture) {
            return false;
        }
        let look = picture.effect_look();
        let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
        if opacity == 0 {
            return true;
        }
        let placement = (self.scroll, self.origin, self.scale.max(1));
        let placed = Placed::new(picture, &look, opacity, placement);
        let (at, size) = window_box(&placed, (*width, *height), self.picture_box);
        if misses_frame(frame, at, size) {
            return true;
        }
        let (texel, key) = &*WHITE_TEXEL;
        let texref = list.texture(*key, texel);
        push_two_pass(
            list,
            Quad {
                texture: texref,
                cell: Rect::new(0, 0, 1, 1),
                shape: Shape::Axis {
                    at,
                    size,
                    flip: (false, false),
                },
                filter: Filter::Nearest,
                paint: Paint::picture(look.color, picture.effects.tint(), opacity, picture.blend),
                mask_color: [0; 3],
                band: None,
            },
            (self.pma_textures, self.centre_sampling),
        );
        true
    }

    /// Appends `picture`'s quad when it is a file picture; `false` for a text or window picture.
    pub(super) fn file_quad(
        &self,
        list: &mut DrawList<'a>,
        picture: &'a Picture,
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
    ) -> bool {
        // Every walk over the layer's pictures comes here first, window pictures included.
        place_picture(list, picture, picture.link_to_scroll);
        self.file_quad_placed(list, picture, frame, keys)
    }

    /// [`Self::file_quad`] once the list knows where `picture` goes.
    fn file_quad_placed(
        &self,
        list: &mut DrawList<'a>,
        picture: &'a Picture,
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
    ) -> bool {
        let PictureSource::File(file) = &picture.source else {
            return false;
        };
        let look = picture.effect_look();
        let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
        let Some(source) = self.textures.get(file) else {
            return true;
        };
        if opacity == 0 {
            return true;
        }
        let filtered = if picture.filters.is_empty() {
            None
        } else {
            // Without the cached image there is nothing the list can borrow.
            let cached = self.filtered.and_then(|c| c.get(file, &picture.filters));
            if cached.is_none() {
                return false;
            }
            cached
        };
        let texture = filtered.map_or(source, |(image, _)| image);
        let placement = (self.scroll, self.origin, self.scale.max(1));
        let placed = Placed::new(picture, &look, opacity, placement);
        let Some(shape) = file_picture_shape(
            &placed,
            texture,
            frame,
            (
                self.bilinear && !picture.nearest_scaling,
                self.pattern_last_cell,
                self.picture_box,
            ),
        ) else {
            return true;
        };
        let key = filtered.map_or_else(|| keys(file, source), |(_, key)| key);
        let texref = list.texture(key, texture);
        let paint = Paint::picture(look.color, picture.effects.tint(), opacity, picture.blend);
        let (cell, shape, filter) = match shape {
            FileShape::Quad { cell, corners } => {
                let corners = corners.map(|(x, y)| (x as f32, y as f32));
                let affine = Shape::Affine {
                    corners,
                    clip: false,
                };
                (cell, affine, Filter::Nearest)
            }
            FileShape::Rotated { cell, turn } => {
                let (sx, sy) = turn.scale;
                if sx <= 0.0 || sy <= 0.0 {
                    return true;
                }
                let corners = rotated_corners(cell, turn).map(to_f32);
                (
                    cell,
                    Shape::Affine {
                        corners,
                        clip: true,
                    },
                    Filter::Nearest,
                )
            }
            FileShape::Stretched {
                cell,
                at,
                size,
                flip,
                bilinear,
            } => {
                let filter = if bilinear {
                    Filter::Bilinear
                } else {
                    Filter::Nearest
                };
                (cell, Shape::Axis { at, size, flip }, filter)
            }
        };
        push_two_pass(
            list,
            Quad {
                texture: texref,
                cell,
                shape,
                filter,
                paint,
                mask_color: [0; 3],
                band: None,
            },
            (self.pma_textures, self.centre_sampling),
        );
        true
    }
}

/// Tells a list drawing at the display's resolution how to place `picture` ([`DrawList::placed`];
/// otherwise nothing).
fn place_picture(list: &mut DrawList<'_>, picture: &Picture, moves: bool) {
    let look = picture.effect_look();
    let exact = look.zoom_width.unsigned_abs() == 100 && look.zoom_height.unsigned_abs() == 100;
    list.place_picture(moves, picture.nearest_scaling, exact);
}

/// Appends `quad`; when its paint is brighter than 255 in any channel, as two quads: the capped
/// brightness with the paint's blend, then the excess added, as the CPU draws it.
///
/// `pma` is whether the texture is held premultiplied by its alpha
/// ([`PictureLayer::pma_textures`]): its color is then weighted by the alpha again in a
/// `Multiply` first pass and in the second pass. `centre` is [`PictureLayer::centre_sampling`].
fn push_two_pass(list: &mut DrawList<'_>, quad: Quad, (pma, centre): (bool, bool)) {
    let multiply = quad.paint.blend == BlendMode::Multiply;
    let Some(extra) = quad.paint.excess_pass() else {
        list.push(Quad {
            paint: Paint {
                premul: pma && multiply,
                centre,
                ..quad.paint
            },
            ..quad
        });
        return;
    };
    list.push(Quad {
        paint: Paint {
            premul: pma && multiply,
            centre,
            ..quad.paint.first_pass()
        },
        ..quad
    });
    list.push(Quad {
        paint: Paint {
            premul: pma,
            centre,
            ..extra
        },
        ..quad
    });
}

/// A frame point the CPU computes in `f64`, as the vertex data's `f32` (frame coordinates are
/// small, so only sub-pixel digits far below a texel are lost).
#[expect(
    clippy::cast_possible_truncation,
    reason = "frame coordinates fit f32; the lost digits are far below a pixel"
)]
fn to_f32((x, y): (f64, f64)) -> (f32, f32) {
    (x as f32, y as f32)
}
