//! The map's zoom (command 290, target 2, `wolf_core::screen::MapZoom`)
//! applied to the map layer: Game.exe draws a screen point `p` of the map
//! and its characters at `p + (p - center) × (zoom - 100) / 100`,
//! so the map grows or shrinks around `center` while the
//! pictures and windows keep their size.
//!
//! Game.exe draws each tile, sprite and panorama image at the zoomed size, zooming
//! in and out alike, and so does this (`ZoomedDraw`): the scene passes rasterize
//! straight into the frame, over the inverse-mapped part of the map the zoomed
//! screen shows. No map layer is drawn at its own size and scaled afterwards: a
//! zoom-in draws only the tiles it shows, and a zoom-out fills the screen past the
//! unzoomed view.

use crate::camera::Camera2D;
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::texture::{PixelView, Rect, Texture, blit_bilinear, blit_stretched};
use wolf_core::picture::BlendMode;

/// Zoom percentage at which the map is drawn as it is.
const ACTUAL_SIZE: i64 = 100;

/// A map zoom other than 100 % drawn directly: the parameters the scene passes take
/// to place each tile quarter, character and panorama image at its zoomed
/// position and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ZoomedDraw {
    /// The zoom's fixed point, in screen pixels.
    center: (i32, i32),
    /// The zoom: at least 1, and never 100.
    percent: i64,
    /// Whether images are sampled bilinearly instead of nearest.
    bilinear: bool,
    /// The frame the map is drawn into.
    screen: (u32, u32),
}

impl ZoomedDraw {
    /// The direct zoomed drawing for `zoom` (`(center, percent)`) on a `screen` frame, or `None`
    /// when the map is not zoomed (none, or 100 %). Percentages below 1 are taken as 1.
    pub(crate) fn new(
        zoom: Option<((i32, i32), i32)>,
        bilinear: bool,
        screen: (u32, u32),
    ) -> Option<Self> {
        let (center, percent) = zoom?;
        let percent = i64::from(percent.max(1));
        (percent != ACTUAL_SIZE).then_some(Self {
            center,
            percent,
            bilinear,
            screen,
        })
    }

    /// Whether images are sampled bilinearly instead of nearest.
    pub(crate) const fn bilinear(&self) -> bool {
        self.bilinear
    }

    /// A camera-relative tile edge `p` on the axis whose center is `center`, zoomed:
    /// `p + (p - center) * (zoom - 100) / 100` in double precision, truncated. Every tile
    /// quarter places its edges with this, so the quarters that share an edge share the
    /// zoomed one and leave no seam.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn edge(&self, p: i32, center: i32) -> i32 {
        let (p, c) = (f64::from(p), f64::from(center));
        let percent = self.percent as f64;
        (p + (p - c) * (percent - 100.0) / 100.0) as i32
    }

    /// A character's camera-relative position `p` on the axis whose center is `center`, zoomed:
    /// `p + trunc((p - center) * (zoom - 100) / 100)`.
    fn point(&self, p: i32, center: i32) -> i32 {
        let moved = i64::from(p) - i64::from(center);
        let shift = moved * (self.percent - ACTUAL_SIZE) / ACTUAL_SIZE;
        i32::try_from(i64::from(p) + shift).unwrap_or(p)
    }

    /// A length of `size` pixels, zoomed: `size * zoom / 100`.
    fn length(&self, size: u32) -> i32 {
        i32::try_from(i64::from(size) * self.percent / ACTUAL_SIZE).unwrap_or(i32::MAX)
    }

    /// The camera-relative point `(x, y)` zoomed without truncating: where [`Self::tile_rect`]
    /// and [`Self::sprite_rect`] put corners when a frame is drawn at the display's resolution.
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn project_f32(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let factor = self.percent as f32 / ACTUAL_SIZE as f32;
        let axis = |p: f32, c: i32| c as f32 + (p - c as f32) * factor;
        (axis(x, self.center.0), axis(y, self.center.1))
    }

    /// The span, along one axis of `screen` pixels centered on `center`, of the unzoomed
    /// camera-relative map the zoomed screen shows: `[c + (0 - c) * 100 / zoom,
    /// c + (screen - c) * 100 / zoom]`, widened to whole pixels.
    fn unzoomed_span(&self, center: i32, screen: u32) -> (i32, i32) {
        let c = i64::from(center);
        let low = c + (-c * ACTUAL_SIZE).div_euclid(self.percent);
        let high =
            c + ((i64::from(screen) - c) * ACTUAL_SIZE + self.percent - 1).div_euclid(self.percent);
        let clamp = |value: i64| i32::try_from(value).unwrap_or(0);
        (clamp(low), clamp(high))
    }

    /// The unzoomed camera-relative rectangle the zoomed screen shows, `(left, top, right,
    /// bottom)`.
    pub(crate) fn unzoomed_view(&self) -> (i32, i32, i32, i32) {
        let (left, right) = self.unzoomed_span(self.center.0, self.screen.0);
        let (top, bottom) = self.unzoomed_span(self.center.1, self.screen.1);
        (left, top, right, bottom)
    }

    /// `camera` widened to see the [`Self::unzoomed_view`]: what tile and character culling
    /// must cover so the zoomed screen is filled.
    pub(crate) fn culling_camera(&self, camera: &Camera2D) -> Camera2D {
        let (left, top, right, bottom) = self.unzoomed_view();
        #[allow(clippy::cast_precision_loss)]
        let (dx, dy) = (left as f32, top as f32);
        Camera2D {
            viewport_width: u32::try_from(right - left).unwrap_or(0),
            viewport_height: u32::try_from(bottom - top).unwrap_or(0),
            x: camera.x + dx,
            y: camera.y + dy,
        }
    }

    /// The `(x1, y1, x2, y2)` screen rectangle of a `width` x `height` image whose top-left
    /// corner is at the camera-relative `(x, y)`, with each edge zoomed ([`Self::edge`]).
    pub(crate) fn tile_rect(&self, (x, y): (i32, i32), (width, height): (u32, u32)) -> Rect4 {
        let to_i32 = |size: u32| i32::try_from(size).unwrap_or(i32::MAX);
        (
            self.edge(x, self.center.0),
            self.edge(y, self.center.1),
            self.edge(x.saturating_add(to_i32(width)), self.center.0),
            self.edge(y.saturating_add(to_i32(height)), self.center.1),
        )
    }

    /// The `(x1, y1, x2, y2)` screen rectangle of a `width` x `height` character image whose
    /// top-left corner is at the camera-relative `(x, y)`: the corner moves
    /// ([`Self::point`]) and the size scales ([`Self::length`]).
    pub(crate) fn sprite_rect(&self, (x, y): (i32, i32), (width, height): (u32, u32)) -> Rect4 {
        let (left, top) = (self.point(x, self.center.0), self.point(y, self.center.1));
        (
            left,
            top,
            left.saturating_add(self.length(width)),
            top.saturating_add(self.length(height)),
        )
    }

    /// Draws the `src` region of `texture` stretched over `rect`, its alpha scaled by
    /// `opacity / 255`: nearest pixel, or bilinear when the zoom samples that way.
    pub(crate) fn blit(
        &self,
        dest: &mut FrameBuffer,
        texture: &Texture,
        src: Rect,
        rect: Rect4,
        opacity: u8,
    ) {
        let (x1, y1, x2, y2) = rect;
        if !self.bilinear {
            texture.blit_rect_stretched(dest, rect, src, opacity);
            return;
        }
        let (Ok(width), Ok(height)) = (u32::try_from(x2 - x1), u32::try_from(y2 - y1)) else {
            return;
        };
        if width == 0 || height == 0 || src.width == 0 || src.height == 0 {
            return;
        }
        blit_bilinear(
            dest,
            texture.view(),
            src,
            (x1, y1),
            (width, height),
            opacity,
        );
    }

    /// Draws the `src` region of `texture` as a tile image with its top-left corner at the
    /// camera-relative `(x, y)`, every edge zoomed ([`Self::tile_rect`]).
    pub(crate) fn blit_tile(
        &self,
        dest: &mut FrameBuffer,
        texture: &Texture,
        src: Rect,
        at: (i32, i32),
    ) {
        let rect = self.tile_rect(at, (src.width, src.height));
        self.blit(dest, texture, src, rect, u8::MAX);
    }

    /// Draws all of `image`, a character already drawn at its own size, with its top-left corner
    /// at the camera-relative `(x, y)`, scaled as a character ([`Self::sprite_rect`]).
    ///
    /// The image is stretched straight from its pixels, nearest or bilinear: no texture of it is
    /// made.
    pub(crate) fn blit_buffer(&self, dest: &mut FrameBuffer, image: &FrameBuffer, at: (i32, i32)) {
        let rect = self.sprite_rect(at, (image.width, image.height));
        self.stretch_image(dest, image, rect);
    }

    /// [`Self::blit_buffer`] combining with `dest` by `blend`. Normal blending is the plain blit;
    /// the others stretch the image into a transparent scratch buffer the size of its zoomed
    /// rectangle, then combine each pixel with `dest` by its own alpha.
    pub(crate) fn blit_buffer_blended(
        &self,
        dest: &mut FrameBuffer,
        image: &FrameBuffer,
        at: (i32, i32),
        blend: BlendMode,
    ) {
        if blend == BlendMode::Normal {
            self.blit_buffer(dest, image, at);
            return;
        }
        let (x1, y1, x2, y2) = self.sprite_rect(at, (image.width, image.height));
        let (Ok(width), Ok(height)) = (u32::try_from(x2 - x1), u32::try_from(y2 - y1)) else {
            return;
        };
        let mut layer = FrameBuffer::new(width, height);
        layer.clear(Color::TRANSPARENT);
        self.stretch_image(&mut layer, image, (0, 0, x2 - x1, y2 - y1));
        for y in 0..height {
            for x in 0..width {
                let Some(color) = layer.get_pixel(x, y) else {
                    continue;
                };
                if color.a == 0 {
                    continue;
                }
                let (Some(dx), Some(dy)) = (x1.checked_add_unsigned(x), y1.checked_add_unsigned(y))
                else {
                    continue;
                };
                let (Ok(ux), Ok(uy)) = (u32::try_from(dx), u32::try_from(dy)) else {
                    continue;
                };
                if let Some(mut under) = dest.get_pixel(ux, uy) {
                    crate::picture::blend_non_normal(color, &mut under, blend);
                    dest.set_pixel(dx, dy, under);
                }
            }
        }
    }

    /// Stretches all of `image` over the `rect` of `dest`, nearest or bilinear.
    fn stretch_image(&self, dest: &mut FrameBuffer, image: &FrameBuffer, rect: Rect4) {
        let src = Rect::new(0, 0, image.width, image.height);
        let view = PixelView {
            pixels: &image.pixels,
            width: image.width,
            height: image.height,
        };
        if !self.bilinear {
            blit_stretched(dest, view, rect, src, u8::MAX);
            return;
        }
        let (x1, y1, x2, y2) = rect;
        let (Ok(width), Ok(height)) = (u32::try_from(x2 - x1), u32::try_from(y2 - y1)) else {
            return;
        };
        blit_bilinear(dest, view, src, (x1, y1), (width, height), u8::MAX);
    }
}

/// A screen rectangle `(x1, y1, x2, y2)`, right and bottom edges excluded.
pub(crate) type Rect4 = (i32, i32, i32, i32);

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A direct zoom of `percent` around `center` on a 1280 x 720 screen.
    fn direct(center: (i32, i32), percent: i32) -> ZoomedDraw {
        ZoomedDraw::new(Some((center, percent)), false, (1280, 720)).unwrap()
    }

    #[test]
    fn every_zoom_but_actual_size_is_drawn_directly() {
        let draw = |zoom| ZoomedDraw::new(zoom, false, (8, 8));
        assert_eq!(draw(None), None);
        assert_eq!(draw(Some(((0, 0), 100))), None);
        for percent in [99, 101, 200, 300] {
            assert!(draw(Some(((0, 0), percent))).is_some(), "{percent}");
        }
        // Below 1 % is taken as 1 %.
        assert_eq!(draw(Some(((0, 0), -5))), draw(Some(((0, 0), 1))));
    }

    #[test]
    fn the_zoomed_screen_shows_the_inverse_mapped_view() {
        // `[c + (0 - c) * 100 / zoom, c + (screen - c) * 100 / zoom]`.
        assert_eq!(
            direct((640, 360), 25).unzoomed_view(),
            (-1920, -1080, 3200, 1800)
        );
        assert_eq!(direct((0, 0), 50).unzoomed_view(), (0, 0, 2560, 1440));
        // Widened to whole pixels: 1280 * 100 / 30 = 4266.67.
        assert_eq!(direct((0, 0), 30).unzoomed_view(), (0, 0, 4267, 2400));
        assert_eq!(
            direct((100, 50), 50).unzoomed_view(),
            (-100, -50, 2460, 1390)
        );
    }

    #[test]
    fn the_culling_camera_covers_the_inverse_mapped_view() {
        let camera = Camera2D {
            viewport_width: 1280,
            viewport_height: 720,
            x: 100.0,
            y: 40.0,
        };
        let culling = direct((640, 360), 25).culling_camera(&camera);
        assert_eq!((culling.x, culling.y), (-1820.0, -1040.0));
        assert_eq!(
            (culling.viewport_width, culling.viewport_height),
            (5120, 2880)
        );
    }

    #[test]
    fn edges_are_zoomed_in_double_precision_and_truncated() {
        let zoom = direct((100, 0), 75);
        // `x + (x - c) * (zoom - 100) / 100.0`: 100 is the center, 20 gives 20 + 20 = 40.
        assert_eq!(zoom.edge(100, 100), 100);
        assert_eq!(zoom.edge(20, 100), 40);
        // 133 + 33 * -0.25 = 124.75, truncated.
        assert_eq!(zoom.edge(133, 100), 124);
        // Adjacent tiles share the edge: one's right is the next's left.
        let tile = (1..40).map(|n| zoom.tile_rect((n * 32 - 7, 0), (32, 32)));
        for (left, right) in tile.clone().zip(tile.skip(1)) {
            assert_eq!(left.2, right.0);
        }
    }

    #[test]
    fn characters_move_by_the_truncated_offset_and_scale_by_the_zoom() {
        let zoom = direct((100, 100), 75);
        // `p + trunc((p - c) * (zoom - 100) / 100)`: 133 + trunc(-8.25), 50 + trunc(12.5).
        assert_eq!(zoom.point(133, 100), 125);
        assert_eq!(zoom.point(50, 100), 62);
        // A 24 x 32 character at (133, 50) is 18 x 24.
        assert_eq!(zoom.sprite_rect((133, 50), (24, 32)), (125, 62, 143, 86));
    }

    #[test]
    fn a_zoom_in_shows_and_draws_the_inverse_mapped_part_of_the_screen() {
        let zoom = direct((640, 360), 300);
        // `[c + (0 - c) * 100 / zoom, c + (screen - c) * 100 / zoom]`, widened.
        assert_eq!(zoom.unzoomed_view(), (426, 240, 854, 480));
        let camera = Camera2D {
            viewport_width: 1280,
            viewport_height: 720,
            x: 100.0,
            y: 40.0,
        };
        let culling = zoom.culling_camera(&camera);
        assert_eq!((culling.x, culling.y), (526.0, 280.0));
        assert_eq!(
            (culling.viewport_width, culling.viewport_height),
            (428, 240)
        );
        // `x + (x - c) * (zoom - 100) / 100`: three times as far from the center.
        assert_eq!(zoom.edge(650, 640), 670);
        assert_eq!(zoom.tile_rect((608, 328), (32, 32)), (544, 264, 640, 360));
        assert_eq!(zoom.sprite_rect((650, 360), (24, 32)), (670, 360, 742, 456));
        // Adjacent tiles share the edge at an uneven zoom too.
        let uneven = direct((101, 0), 133);
        let tiles = (-40..40).map(|n| uneven.tile_rect((n * 32 - 7, 0), (32, 32)));
        for (left, right) in tiles.clone().zip(tiles.skip(1)) {
            assert_eq!(left.2, right.0);
        }
    }
}
