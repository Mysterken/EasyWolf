//! The panorama (遠景画像) pass: a background image tiled over the screen
//! beneath the tilemap.

use crate::camera::{Camera2D, ceil_to_i32, floor_to_i32, round_to_i32};
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};
use crate::zoom::{Rect4, ZoomedDraw};

/// The panorama a frame is drawn over: its image, auto-scroll accumulator
/// (pixels) and camera coupling.
#[derive(Debug, Clone, Copy)]
pub struct Panorama<'a> {
    /// The panorama image.
    pub texture: &'a Texture,
    /// The auto-scroll offset accumulated so far, in pixels `(x, y)`.
    pub accum: (f32, f32),
    /// How the camera scrolls the panorama (see [`render_panorama`]).
    pub scroll_flag: i32,
}

impl Panorama<'_> {
    /// This panorama for a frame drawn with `wide`, whose pixel `(inset.0, inset.1)` is the top-left
    /// of the frame `nominal` would draw, so the wide frame's middle shows exactly the pixels of
    /// the nominal one. A fixed or slowly scrolling panorama is anchored to the frame's own
    /// corner, which the wider frame moves by `inset`; the auto-scroll accumulator absorbs that.
    pub fn for_wider_view(&self, nominal: &Camera2D, wide: &Camera2D, inset: (i32, i32)) -> Self {
        let (base_x, base_y) = scroll_base(self.scroll_flag, nominal.x, nominal.y);
        let (wide_x, wide_y) = scroll_base(self.scroll_flag, wide.x, wide.y);
        #[allow(clippy::cast_precision_loss)]
        let (inset_x, inset_y) = (inset.0 as f32, inset.1 as f32);
        Self {
            accum: (
                base_x + self.accum.0 - inset_x - wide_x,
                base_y + self.accum.1 - inset_y - wide_y,
            ),
            ..*self
        }
    }
}

/// How far the camera scrolls the panorama, per `scroll_flag` (see [`render_panorama`]).
fn scroll_base(scroll_flag: i32, camera_x: f32, camera_y: f32) -> (f32, f32) {
    match scroll_flag {
        0 => (0.0, 0.0),
        divisor if divisor > 1 => {
            let divisor = divisor as f32;
            (camera_x / divisor, camera_y / divisor)
        }
        _ => (camera_x, camera_y),
    }
}

/// Tiles `texture` over `dest`, scrolled by `camera` (in pixels, coupled by
/// `scroll_flag`: 0 fixed, 1 one to one, `n > 1` at `1 / n` of the camera)
/// plus the auto-scroll accumulator.
pub fn render_panorama(
    dest: &mut FrameBuffer,
    texture: &Texture,
    camera_x: f32,
    camera_y: f32,
    accum_x: f32,
    accum_y: f32,
    scroll_flag: i32,
) {
    let full = Rect::new(0, 0, texture.width, texture.height);
    let view = (dest.width, dest.height);
    let scroll = ((camera_x, camera_y), (accum_x, accum_y), scroll_flag);
    panorama_tiles(view, texture, scroll, |x, y| {
        texture.blit_rect(dest, x, y, full);
    });
}

/// The top-left corner of every copy of `texture` [`render_panorama`] draws over a `view`, scrolled
/// by `(camera, accum, scroll_flag)`: shared by the CPU rasterizer and the GPU batcher.
pub(crate) fn panorama_tiles(
    view: (u32, u32),
    texture: &Texture,
    ((camera_x, camera_y), (accum_x, accum_y), scroll_flag): ((f32, f32), (f32, f32), i32),
    draw: impl FnMut(i32, i32),
) {
    if texture.width == 0 || texture.height == 0 {
        return;
    }
    let (base_x, base_y) = scroll_base(scroll_flag, camera_x, camera_y);

    let (tex_w, tex_h) = (texture.width as f32, texture.height as f32);
    let start_x = (-(base_x + accum_x)).rem_euclid(tex_w) - tex_w;
    let start_y = (-(base_y + accum_y)).rem_euclid(tex_h) - tex_h;
    // Each tile sits a whole texture from the last, so rounding the first
    // one's corner places them all.
    for_each_tile(
        view,
        (texture.width, texture.height),
        (round_to_i32(start_x), round_to_i32(start_y)),
        draw,
    );
}

/// The box, as its top-left and bottom-right corners, of every copy of the lattice of
/// [`panorama_tiles`] that reaches into `area` (`(left, top, right, bottom)` of the camera's
/// view), at the scroll's exact fraction. Neighbors are given the very same edge.
pub(crate) fn panorama_tiles_f32(
    texture: &Texture,
    ((camera_x, camera_y), (accum_x, accum_y), scroll_flag): ((f32, f32), (f32, f32), i32),
    (left, top, right, bottom): (f32, f32, f32, f32),
    mut draw: impl FnMut((f32, f32), (f32, f32)),
) {
    if texture.width == 0 || texture.height == 0 {
        return;
    }
    let (base_x, base_y) = scroll_base(scroll_flag, camera_x, camera_y);
    let (tex_w, tex_h) = (texture.width as f32, texture.height as f32);
    let origin_x = (-(base_x + accum_x)).rem_euclid(tex_w) - tex_w;
    let origin_y = (-(base_y + accum_y)).rem_euclid(tex_h) - tex_h;
    let copies = |origin: f32, size: f32, low: f32, high: f32| {
        floor_to_i32((low - origin) / size)..ceil_to_i32((high - origin) / size)
    };
    let edge = |origin: f32, size: f32, copy: i32| origin + copy as f32 * size;
    for row in copies(origin_y, tex_h, top, bottom) {
        for column in copies(origin_x, tex_w, left, right) {
            draw(
                (edge(origin_x, tex_w, column), edge(origin_y, tex_h, row)),
                (
                    edge(origin_x, tex_w, column.saturating_add(1)),
                    edge(origin_y, tex_h, row.saturating_add(1)),
                ),
            );
        }
    }
}

/// [`render_panorama`] under a map zoom out: the image is tiled over the unzoomed view the zoomed
/// screen shows ([`ZoomedDraw::unzoomed_view`]), on the same lattice as the unzoomed panorama,
/// and each copy is drawn between its zoomed edges. It covers the whole frame instead of
/// stopping at the unzoomed screen's edge.
pub(crate) fn render_panorama_zoomed(
    dest: &mut FrameBuffer,
    texture: &Texture,
    camera: (f32, f32),
    accum: (f32, f32),
    scroll_flag: i32,
    zoom: &ZoomedDraw,
) {
    let full = Rect::new(0, 0, texture.width, texture.height);
    let scroll = (camera, accum, scroll_flag);
    panorama_tiles_zoomed(texture, scroll, zoom, |rect| {
        zoom.blit(dest, texture, full, rect, u8::MAX);
    });
}

/// The screen rectangle of every copy of `texture` [`render_panorama_zoomed`] draws, scrolled by
/// `(camera, accum, scroll_flag)` under `zoom`: shared by the CPU rasterizer and the GPU batcher.
pub(crate) fn panorama_tiles_zoomed(
    texture: &Texture,
    ((camera_x, camera_y), accum, scroll_flag): ((f32, f32), (f32, f32), i32),
    zoom: &ZoomedDraw,
    mut draw: impl FnMut(Rect4),
) {
    if texture.width == 0 || texture.height == 0 {
        return;
    }
    let (base_x, base_y) = scroll_base(scroll_flag, camera_x, camera_y);
    let (tex_w, tex_h) = (texture.width as f32, texture.height as f32);
    // The corner of a copy of the lattice, in the unzoomed view.
    let origin_x = round_to_i32((-(base_x + accum.0)).rem_euclid(tex_w) - tex_w);
    let origin_y = round_to_i32((-(base_y + accum.1)).rem_euclid(tex_h) - tex_h);
    let (left, top, right, bottom) = zoom.unzoomed_view();
    let step = |size: u32| i32::try_from(size.max(1)).unwrap_or(i32::MAX);
    let (step_x, step_y) = (step(texture.width), step(texture.height));
    // The first copy whose right / bottom edge is past the view's corner.
    let first = |origin: i32, low: i32, step: i32| {
        origin + (low - origin).div_euclid(step).saturating_mul(step)
    };
    let size = (texture.width, texture.height);
    let mut y = first(origin_y, top, step_y);
    while y < bottom {
        let mut x = first(origin_x, left, step_x);
        while x < right {
            draw(zoom.tile_rect((x, y), size));
            x = x.saturating_add(step_x);
        }
        y = y.saturating_add(step_y);
    }
}

/// Calls `draw` with the top-left corner of every tile of a `texture`-sized
/// image that covers a `view`, the first at `start` (which lies within one
/// texture above and left of the view's corner) and each next one a whole
/// texture further: the four-rectangle wrap the panorama and the fog share.
pub(crate) fn for_each_tile(
    view: (u32, u32),
    texture: (u32, u32),
    start: (i32, i32),
    mut draw: impl FnMut(i32, i32),
) {
    let step = |size: u32| usize::try_from(size.max(1)).unwrap_or(usize::MAX);
    let to_i32 = |size: u32| i32::try_from(size).unwrap_or(i32::MAX);
    let (view_w, view_h) = (to_i32(view.0), to_i32(view.1));
    for y in (start.1..view_h).step_by(step(texture.1)) {
        for x in (start.0..view_w).step_by(step(texture.0)) {
            draw(x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;

    /// A 4 x 2 texture whose pixel `(x, y)` is `Color::rgb(10 + x, 10 + y, 0)`.
    fn texture() -> Texture {
        let pixels = (0..2_u8)
            .flat_map(|y| (0..4_u8).map(move |x| Color::rgb(10 + x, 10 + y, 0)))
            .collect();
        Texture::from_rgba(4, 2, pixels).unwrap()
    }

    fn expected(x: u8, y: u8) -> Option<Color> {
        Some(Color::rgb(10 + x, 10 + y, 0))
    }

    fn draw(camera: (f32, f32), accum: (f32, f32), scroll_flag: i32) -> FrameBuffer {
        let mut dest = FrameBuffer::new(10, 5);
        render_panorama(
            &mut dest,
            &texture(),
            camera.0,
            camera.1,
            accum.0,
            accum.1,
            scroll_flag,
        );
        dest
    }

    #[test]
    fn tiles_the_texture_over_the_whole_viewport() {
        let dest = draw((0.0, 0.0), (0.0, 0.0), 1);
        assert_eq!(dest.get_pixel(0, 0), expected(0, 0));
        assert_eq!(dest.get_pixel(3, 1), expected(3, 1));
        assert_eq!(dest.get_pixel(4, 0), expected(0, 0));
        assert_eq!(dest.get_pixel(9, 4), expected(1, 0));
        assert!(dest.pixels.iter().all(|&p| p != Color::BLACK));
    }

    #[test]
    fn a_fixed_panorama_ignores_the_camera() {
        let dest = draw((7.0, 3.0), (0.0, 0.0), 0);
        assert_eq!(dest.get_pixel(0, 0), expected(0, 0));
        assert_eq!(dest.get_pixel(5, 3), expected(1, 1));
    }

    #[test]
    fn a_scroll_flag_of_one_follows_the_camera_one_to_one() {
        let dest = draw((1.0, 1.0), (0.0, 0.0), 1);
        assert_eq!(dest.get_pixel(0, 0), expected(1, 1));
        assert_eq!(dest.get_pixel(3, 0), expected(0, 1));
    }

    #[test]
    fn a_larger_scroll_flag_divides_the_camera_by_its_value() {
        // base = camera / 4 = 1.
        let dest = draw((4.0, 0.0), (0.0, 0.0), 4);
        assert_eq!(dest.get_pixel(0, 0), expected(1, 0));
        // Flag 2 scrolls at half the camera: base = 4 / 2 = 2.
        let dest = draw((4.0, 0.0), (0.0, 0.0), 2);
        assert_eq!(dest.get_pixel(0, 0), expected(2, 0));
    }

    #[test]
    fn a_negative_camera_wraps_around_the_texture() {
        let dest = draw((-1.0, -1.0), (0.0, 0.0), 1);
        assert_eq!(dest.get_pixel(0, 0), expected(3, 1));
        assert!(dest.pixels.iter().all(|&p| p != Color::BLACK));
    }

    #[test]
    fn the_auto_scroll_accumulator_shifts_the_panorama() {
        let dest = draw((0.0, 0.0), (2.0, 1.0), 0);
        assert_eq!(dest.get_pixel(0, 0), expected(2, 1));
        assert_eq!(dest.get_pixel(2, 0), expected(0, 1));
    }

    #[test]
    fn camera_and_accumulator_add_up() {
        let dest = draw((1.0, 0.0), (1.0, 0.0), 1);
        assert_eq!(dest.get_pixel(0, 0), expected(2, 0));
    }

    #[test]
    fn every_pixel_is_covered_for_any_offset() {
        for cx in -9..9 {
            for cy in -5..5 {
                let dest = draw((cx as f32, cy as f32), (0.0, 0.0), 1);
                assert!(
                    dest.pixels.iter().all(|&p| p != Color::BLACK),
                    "uncovered pixel at camera ({cx}, {cy})"
                );
            }
        }
    }

    #[test]
    fn an_empty_texture_draws_nothing() {
        let mut dest = FrameBuffer::new(4, 4);
        let empty = Texture::from_rgba(0, 0, Vec::new()).unwrap();
        render_panorama(&mut dest, &empty, 1.0, 1.0, 0.0, 0.0, 1);
        assert!(dest.pixels.iter().all(|&p| p == Color::BLACK));
    }

    /// The wide frame's middle equals the nominal frame, whatever the scroll flag.
    #[test]
    fn a_wider_view_shows_the_nominal_frame_in_its_middle() {
        let nominal_camera = Camera2D {
            x: 13.0,
            y: 7.0,
            viewport_width: 10,
            viewport_height: 5,
        };
        let wide_camera = Camera2D {
            x: nominal_camera.x - 3.0,
            y: nominal_camera.y - 2.0,
            viewport_width: 16,
            viewport_height: 9,
        };
        let texture = texture();
        for flag in [0, 1, 2, 3, 5] {
            let panorama = Panorama {
                texture: &texture,
                accum: (1.5, 0.0),
                scroll_flag: flag,
            };
            let mut nominal = FrameBuffer::new(10, 5);
            render_panorama(
                &mut nominal,
                &texture,
                nominal_camera.x,
                nominal_camera.y,
                panorama.accum.0,
                panorama.accum.1,
                flag,
            );
            let adjusted = panorama.for_wider_view(&nominal_camera, &wide_camera, (3, 2));
            let mut wide = FrameBuffer::new(16, 9);
            render_panorama(
                &mut wide,
                &texture,
                wide_camera.x,
                wide_camera.y,
                adjusted.accum.0,
                adjusted.accum.1,
                flag,
            );
            let mut middle = FrameBuffer::new(10, 5);
            middle.copy_region_from(&wide, 3, 2);
            assert_eq!(middle, nominal, "scroll flag {flag}");
        }
    }
}
