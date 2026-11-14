//! The pulse that marks the tile a tap or click sent the hero to: a white
//! ring that swells and fades over [`RING_FRAMES`] simulation ticks. It is an
//! engine feature (Game.exe has no such input); the host draws it over the
//! map, under pictures and windows.

use crate::camera::Camera2D;
use crate::color::Color;
use crate::framebuffer::FrameBuffer;

/// Ticks the pulse lasts: about 260 ms at 60 ticks a second.
pub const RING_FRAMES: u8 = 16;
/// The ring's radius in pixels on its first tick and on its last.
pub const START_RADIUS: f32 = 8.0;
/// The ring's radius in pixels at the end of the pulse.
pub const END_RADIUS: f32 = 24.0;
/// The ring's opacity on its first tick; it is clear on the last.
pub const START_ALPHA: f32 = 0.8;
/// The ring's line width in pixels.
const STROKE: f32 = 2.0;

/// A pulse centred on a tile of the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapRing {
    /// The tile's centre in world pixels.
    center: (i32, i32),
    /// Ticks since the tap, `0..=RING_FRAMES`.
    frame: u8,
}

impl TapRing {
    /// A pulse on `tile`, of tiles of `tile_size` pixels.
    pub fn at_tile(tile: (i32, i32), tile_size: i32) -> Self {
        let centre = |tile: i32| tile.saturating_mul(tile_size).saturating_add(tile_size / 2);
        Self {
            center: (centre(tile.0), centre(tile.1)),
            frame: 0,
        }
    }

    /// The tile's centre in world pixels.
    pub fn center(&self) -> (i32, i32) {
        self.center
    }

    /// Ticks since the tap.
    pub fn frame(&self) -> u8 {
        self.frame
    }

    /// Moves on one tick.
    pub fn tick(&mut self) {
        self.frame = (self.frame + 1).min(RING_FRAMES);
    }

    /// Whether the pulse is over.
    pub fn is_finished(&self) -> bool {
        self.frame >= RING_FRAMES
    }

    /// How far the pulse is: 0 on its first tick, 1 on its last.
    fn progress(&self) -> f32 {
        let last = RING_FRAMES - 1;
        f32::from(self.frame.min(last)) / f32::from(last)
    }

    /// The ring's radius in pixels now.
    pub fn radius(&self) -> f32 {
        START_RADIUS + (END_RADIUS - START_RADIUS) * self.progress()
    }

    /// The ring's opacity now, `0.0..=1.0`.
    pub fn alpha(&self) -> f32 {
        START_ALPHA * (1.0 - self.progress())
    }

    /// Draws the ring over `dest`, the scene seen through `camera` (with the
    /// screen shake already in it) and the map zoom `(center, percent)`
    /// that scales the map around a screen point: the ring follows its
    /// tile there, at its own size. Clipped by the buffer.
    pub fn draw(&self, dest: &mut FrameBuffer, camera: &Camera2D, zoom: ((i32, i32), i32)) {
        let alpha = self.alpha();
        if alpha <= 0.0 {
            return;
        }
        let (x, y) = camera.world_to_screen(self.center.0 as f32, self.center.1 as f32);
        let (x, y) = zoomed((x, y), zoom);
        let radius = self.radius();
        let reach = radius + STROKE;
        #[allow(clippy::cast_possible_truncation)]
        let span = reach.ceil() as i32;
        for dy in -span..=span {
            for dx in -span..=span {
                // The distance from the ring's centre to the pixel's.
                let distance = ((dx as f32).powi(2) + (dy as f32).powi(2)).sqrt();
                // One pixel of soft edge on each side of the line.
                let coverage = (STROKE / 2.0 + 0.5 - (distance - radius).abs()).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    dest.blend_pixel(
                        x.saturating_add(dx),
                        y.saturating_add(dy),
                        Color::rgba(255, 255, 255, opacity(alpha * coverage)),
                    );
                }
            }
        }
    }
}

/// `alpha` (`0.0..=1.0`) as an 8-bit opacity.
fn opacity(alpha: f32) -> u8 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

/// A screen point as Game.exe draws it under the map zoom: `c + (p - c) × z
/// / 100` (`wolf_render::zoom`).
fn zoomed((x, y): (i32, i32), ((cx, cy), percent): ((i32, i32), i32)) -> (i32, i32) {
    let scale = |p: i32, c: i32| {
        let moved = i64::from(c) + i64::from(p - c) * i64::from(percent.max(1)) / 100;
        i32::try_from(moved).unwrap_or(p)
    };
    (scale(x, cx), scale(y, cy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn camera() -> Camera2D {
        Camera2D::new(64, 64)
    }

    #[test]
    fn the_ring_is_centred_on_its_tile() {
        let ring = TapRing::at_tile((3, 2), 32);
        assert_eq!(ring.center(), (3 * 32 + 16, 2 * 32 + 16));
        assert_eq!(TapRing::at_tile((-1, 0), 32).center(), (-16, 16));
    }

    #[test]
    fn it_swells_from_8_to_24_pixels_and_fades_from_0_8_to_clear() {
        let mut ring = TapRing::at_tile((0, 0), 32);
        assert_eq!((ring.radius(), ring.alpha()), (8.0, 0.8));
        let mut last = (ring.radius(), ring.alpha());
        for _ in 1..RING_FRAMES {
            ring.tick();
            assert!(ring.radius() > last.0 && ring.alpha() < last.1, "{ring:?}");
            last = (ring.radius(), ring.alpha());
        }
        assert_eq!((ring.radius(), ring.alpha()), (24.0, 0.0));
    }

    #[test]
    fn it_lasts_sixteen_ticks() {
        let mut ring = TapRing::at_tile((0, 0), 32);
        for tick in 0..RING_FRAMES {
            assert!(!ring.is_finished(), "tick {tick}");
            ring.tick();
        }
        assert!(ring.is_finished());
        ring.tick();
        assert_eq!(ring.frame(), RING_FRAMES, "it stays at its end");
    }

    #[test]
    fn it_draws_a_white_ring_around_an_empty_centre() {
        let mut frame = FrameBuffer::new(64, 64);
        // Tile (1, 1) of 32 pixel tiles: centre (48, 48).
        let ring = TapRing::at_tile((1, 1), 32);
        ring.draw(&mut frame, &camera(), ((0, 0), 100));
        let at = |x, y| frame.get_pixel(x, y).unwrap();
        // The line passes 8 pixels from the centre, and is as opaque as
        // the pulse starts: 0.8 of white over black.
        assert_eq!(at(56, 48), Color::rgb(204, 204, 204));
        assert_eq!(at(48, 40), Color::rgb(204, 204, 204));
        // Nothing at the centre, nor beyond the line.
        assert_eq!(at(48, 48), Color::BLACK);
        assert_eq!(at(48, 60), Color::BLACK);
    }

    #[test]
    fn a_fading_ring_is_dimmer_and_a_finished_one_draws_nothing() {
        let mut ring = TapRing::at_tile((1, 1), 32);
        for _ in 0..8 {
            ring.tick();
        }
        let mut frame = FrameBuffer::new(96, 96);
        ring.draw(&mut frame, &camera(), ((0, 0), 100));
        // 8 + 16 * 8 / 15 = 16.5 pixels, the line's pixel 17 from the centre.
        let radius = 17;
        let on_line = frame.get_pixel(48 + radius, 48).unwrap();
        assert!(on_line.r > 0 && on_line.r < 204, "{on_line:?}");
        ring.tick();
        while !ring.is_finished() {
            ring.tick();
        }
        let mut blank = FrameBuffer::new(64, 64);
        ring.draw(&mut blank, &camera(), ((0, 0), 100));
        assert_eq!(blank, FrameBuffer::new(64, 64));
    }

    #[test]
    fn it_follows_the_camera_and_is_clipped_by_the_buffer() {
        let mut moved = camera();
        moved.x = 16.0;
        moved.y = 32.0;
        let mut frame = FrameBuffer::new(64, 64);
        // Tile (1, 1) is at (32, 16) on this screen: a point right of it.
        TapRing::at_tile((1, 1), 32).draw(&mut frame, &moved, ((0, 0), 100));
        assert_eq!(frame.get_pixel(40, 16).unwrap(), Color::rgb(204, 204, 204));
        // A tile off the screen draws nothing and does not panic.
        let mut away = FrameBuffer::new(64, 64);
        TapRing::at_tile((40, 40), 32).draw(&mut away, &camera(), ((0, 0), 100));
        assert_eq!(away, FrameBuffer::new(64, 64));
        // The corner: clipped, not wrapped.
        let mut corner = FrameBuffer::new(64, 64);
        TapRing::at_tile((0, 0), 32).draw(&mut corner, &camera(), ((0, 0), 100));
        assert_eq!(corner.get_pixel(24, 16).unwrap(), Color::rgb(204, 204, 204));
        assert_eq!(corner.get_pixel(63, 63).unwrap(), Color::BLACK);
    }

    #[test]
    fn the_map_zoom_moves_the_ring_with_its_tile_but_does_not_resize_it() {
        // Zoom 200 % around the screen's top left: the tile centre (16, 16)
        // is drawn at (32, 32).
        let mut frame = FrameBuffer::new(64, 64);
        TapRing::at_tile((0, 0), 32).draw(&mut frame, &camera(), ((0, 0), 200));
        assert_eq!(frame.get_pixel(40, 32).unwrap(), Color::rgb(204, 204, 204));
        assert_eq!(frame.get_pixel(32, 32).unwrap(), Color::BLACK);
        // 100 % and a zero percent that is taken as 1 do not panic.
        assert_eq!(zoomed((10, 20), ((0, 0), 100)), (10, 20));
        assert_eq!(zoomed((10, 20), ((0, 0), 0)), (0, 0));
    }
}
