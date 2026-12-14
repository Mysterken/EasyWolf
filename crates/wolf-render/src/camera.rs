//! 2D viewport camera with map boundary clamping.

/// A viewport of `viewport_width` x `viewport_height` pixels whose top-left
/// corner sits at world position `(x, y)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera2D {
    /// Viewport width in pixels.
    pub viewport_width: u32,
    /// Viewport height in pixels.
    pub viewport_height: u32,
    /// World x of the viewport's left edge, in pixels.
    pub x: f32,
    /// World y of the viewport's top edge, in pixels.
    pub y: f32,
}

impl Camera2D {
    /// Creates a camera with a `viewport_width` x `viewport_height` viewport at the world origin.
    pub fn new(viewport_width: u32, viewport_height: u32) -> Self {
        Self {
            viewport_width,
            viewport_height,
            x: 0.0,
            y: 0.0,
        }
    }

    /// Centers the viewport on `(target_x, target_y)`, clamped so it never shows
    /// outside a map of `map_width_px` x `map_height_px`. On an axis where the map
    /// is smaller than the viewport, the map is centered instead. On an axis where the map wraps
    /// (`loops`, the map's loop setting) the viewport is centered on the target, never clamped:
    /// the tiles and characters past the map's edge are the other side's.
    pub fn update(
        &mut self,
        target_x: f32,
        target_y: f32,
        map_width_px: f32,
        map_height_px: f32,
        loops: (bool, bool),
    ) {
        self.x = follow_axis(target_x, self.viewport_width as f32, map_width_px, loops.0);
        self.y = follow_axis(
            target_y,
            self.viewport_height as f32,
            map_height_px,
            loops.1,
        );
    }

    /// This camera with everything drawn `(dx, dy)` pixels further right
    /// and down, as the screen shake moves the map and its characters
    /// (command 280, `wolf_core::screen::ScreenShake`).
    pub fn shifted(&self, (dx, dy): (i32, i32)) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let (dx, dy) = (dx as f32, dy as f32);
        Self {
            x: self.x - dx,
            y: self.y - dy,
            ..self.clone()
        }
    }

    /// This camera with its viewport widened or heightened to the shape of a screen of
    /// `target_aspect` (width over height), so a screen wider or taller than the game's
    /// `nominal_width` x `nominal_height` shows more of the map instead of bars. The nominal view
    /// stays in the middle of the new one: the extra pixels split evenly between the two sides, and
    /// a screen of the game's own shape (or an aspect that is no positive finite number) changes
    /// nothing. Only the viewport grows: this is not [`Self::update`], so the map's edges do not
    /// move the nominal view.
    pub fn with_aspect_extension(
        &self,
        target_aspect: f32,
        nominal_width: u32,
        nominal_height: u32,
    ) -> Self {
        let unchanged = || Self {
            viewport_width: nominal_width,
            viewport_height: nominal_height,
            ..self.clone()
        };
        if nominal_width == 0
            || nominal_height == 0
            || !target_aspect.is_finite()
            || target_aspect <= 0.0
        {
            return unchanged();
        }
        let (width, height) = Self::extended_size(target_aspect, nominal_width, nominal_height);
        if (width, height) == (nominal_width, nominal_height) {
            return unchanged();
        }
        let (margin_x, margin_y) =
            extension_margin((width, height), (nominal_width, nominal_height));
        Self {
            viewport_width: width,
            viewport_height: height,
            x: self.x - margin_x,
            y: self.y - margin_y,
        }
    }

    /// The size of the view that fills a screen of `target_aspect` (width over height) around a
    /// `nominal_width` x `nominal_height` game view: the nominal height with more columns on a
    /// wider screen, the nominal width with more rows on a taller one. The extra is rounded up to an
    /// even number of pixels, so both sides get the same whole margin. Never smaller than the
    /// nominal view; a screen of the game's own shape, or an aspect that is no positive finite
    /// number, gives the nominal size.
    pub fn extended_size(
        target_aspect: f32,
        nominal_width: u32,
        nominal_height: u32,
    ) -> (u32, u32) {
        if nominal_width == 0
            || nominal_height == 0
            || !target_aspect.is_finite()
            || target_aspect <= 0.0
        {
            return (nominal_width, nominal_height);
        }
        #[allow(clippy::cast_precision_loss)]
        let (nominal_w, nominal_h) = (nominal_width as f32, nominal_height as f32);
        let nominal_aspect = nominal_w / nominal_h;
        let (width, height) = if target_aspect > nominal_aspect {
            // Wider: more columns.
            (round_to_u32(nominal_h * target_aspect), nominal_height)
        } else if target_aspect < nominal_aspect {
            // Taller: more rows.
            (nominal_width, round_to_u32(nominal_w / target_aspect))
        } else {
            return (nominal_width, nominal_height);
        };
        // Never smaller than the game's own view, whatever the rounding did.
        let (width, height) = (width.max(nominal_width), height.max(nominal_height));
        // The extra is split between the two sides, so it is made even: each side gets whole
        // pixels, and the game view sits exactly in the middle of the widened one, with no
        // half-pixel seam between the game's pixels and the margins.
        (
            nominal_width.saturating_add(even_up(width - nominal_width)),
            nominal_height.saturating_add(even_up(height - nominal_height)),
        )
    }

    /// [`Self::update`] for a view widened to `extended` pixels ([`Self::extended_size`]): the
    /// widened view, not the nominal one, is what is clamped against the map, so that the map's
    /// edges stick to the screen's edges whenever the map is big enough to fill the screen (and a
    /// smaller map is centered). The nominal view this camera describes sits in the middle of the
    /// widened one, so `extended.x + margin_x == self.x` and the nominal frame and the widened
    /// scene stay in step ([`Self::with_aspect_extension`] takes the same margin off). A looping
    /// axis (`loops`) is centered on the target, unclamped, as in [`Self::update`].
    pub fn update_extended(
        &mut self,
        target_x: f32,
        target_y: f32,
        map_width_px: f32,
        map_height_px: f32,
        extended: (u32, u32),
        loops: (bool, bool),
    ) {
        let (extended_w, extended_h) = (
            extended.0.max(self.viewport_width),
            extended.1.max(self.viewport_height),
        );
        let (margin_x, margin_y) = extension_margin(
            (extended_w, extended_h),
            (self.viewport_width, self.viewport_height),
        );
        #[allow(clippy::cast_precision_loss)]
        let (extended_x, extended_y) = (
            follow_axis(target_x, extended_w as f32, map_width_px, loops.0),
            follow_axis(target_y, extended_h as f32, map_height_px, loops.1),
        );
        self.x = extended_x + margin_x;
        self.y = extended_y + margin_y;
    }

    /// The viewport's top-left corner in whole pixels, rounded as
    /// [`Self::world_to_screen`] rounds: the scroll to use for everything that
    /// works in integer pixels.
    pub fn rounded_origin(&self) -> (i32, i32) {
        (round_to_i32(self.x), round_to_i32(self.y))
    }

    /// A world position in screen coordinates, keeping the sub-pixel fraction.
    pub fn world_to_screen_f32(&self, world_x: f32, world_y: f32) -> (f32, f32) {
        (world_x - self.x, world_y - self.y)
    }

    /// Rounds a world position to integer screen coordinates.
    pub fn world_to_screen(&self, world_x: f32, world_y: f32) -> (i32, i32) {
        (
            round_to_i32(world_x - self.x),
            round_to_i32(world_y - self.y),
        )
    }
}

/// The whole pixels of an `extended` view on each side of the `nominal` one: the extra is split
/// evenly (an [`Camera2D::extended_size`] view is wider by an even number of pixels, so none
/// is left over).
fn extension_margin(extended: (u32, u32), nominal: (u32, u32)) -> (f32, f32) {
    #[allow(clippy::cast_precision_loss)]
    let margin = |extended: u32, nominal: u32| (extended.saturating_sub(nominal) / 2) as f32;
    (margin(extended.0, nominal.0), margin(extended.1, nominal.1))
}

/// `delta` made even by adding one to an odd one (saturating).
fn even_up(delta: u32) -> u32 {
    delta.saturating_add(delta & 1)
}

/// One axis of [`Camera2D::update`]: centered on `target`, clamped to the map unless it `wraps`,
/// or pinned to the top-left (0) when the map is no bigger than the viewport.
fn follow_axis(target: f32, viewport: f32, map: f32, wraps: bool) -> f32 {
    if wraps {
        target - viewport / 2.0
    } else if map <= viewport {
        0.0
    } else {
        (target - viewport / 2.0).clamp(0.0, map - viewport)
    }
}

/// Nearest `u32`, saturating at the type's bounds; NaN maps to 0.
fn round_to_u32(value: f32) -> u32 {
    // `as` from float saturates and maps NaN to 0, which is the intended clamp.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rounded = value.round() as u32;
    rounded
}

/// Nearest `i32`, saturating at the type's bounds; NaN maps to 0.
pub(crate) fn round_to_i32(value: f32) -> i32 {
    // `as` from float saturates and maps NaN to 0, which is the intended clamp.
    #[allow(clippy::cast_possible_truncation)]
    let rounded = value.round() as i32;
    rounded
}

/// Largest `i32` not above `value`, saturating; NaN maps to 0.
pub(crate) fn floor_to_i32(value: f32) -> i32 {
    #[allow(clippy::cast_possible_truncation)]
    let floored = value.floor() as i32;
    floored
}

/// Smallest `i32` not below `value`, saturating; NaN maps to 0.
pub(crate) fn ceil_to_i32(value: f32) -> i32 {
    #[allow(clippy::cast_possible_truncation)]
    let ceiled = value.ceil() as i32;
    ceiled
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A map that wraps on neither axis.
    const NO_LOOP: (bool, bool) = (false, false);

    /// A 320 x 240 viewport over a 640 x 480 map.
    fn camera_at(target: (f32, f32)) -> Camera2D {
        let mut camera = Camera2D::new(320, 240);
        camera.update(target.0, target.1, 640.0, 480.0, NO_LOOP);
        camera
    }

    #[test]
    fn centers_on_target() {
        let camera = camera_at((320.0, 240.0));
        assert_eq!((camera.x, camera.y), (160.0, 120.0));
        assert_eq!(camera.world_to_screen(320.0, 240.0), (160, 120));
    }

    #[test]
    fn clamps_at_top_left() {
        let camera = camera_at((10.0, 20.0));
        assert_eq!((camera.x, camera.y), (0.0, 0.0));
        let camera = camera_at((-500.0, -500.0));
        assert_eq!((camera.x, camera.y), (0.0, 0.0));
    }

    #[test]
    fn clamps_at_bottom_right() {
        let camera = camera_at((630.0, 470.0));
        assert_eq!((camera.x, camera.y), (320.0, 240.0));
        // The map's last pixel lands on the viewport's last pixel.
        assert_eq!(camera.world_to_screen(639.0, 479.0), (319, 239));
    }

    #[test]
    fn pins_a_map_smaller_than_the_viewport_top_left() {
        let mut camera = Camera2D::new(320, 240);
        camera.update(50.0, 50.0, 160.0, 240.0, NO_LOOP);
        // Narrower: flush left; equal height: flush top.
        assert_eq!((camera.x, camera.y), (0.0, 0.0));
        assert_eq!(camera.world_to_screen(0.0, 0.0), (0, 0));
    }

    #[test]
    fn a_narrow_tall_map_on_a_wide_viewport_pins_x_and_follows_y() {
        let mut camera = Camera2D::new(1280, 720);
        camera.update(128.0, 900.0, 256.0, 1280.0, NO_LOOP);
        assert_eq!((camera.x, camera.y), (0.0, 540.0));
    }

    #[test]
    fn mixes_clamping_and_top_left_pinning_per_axis() {
        let mut camera = Camera2D::new(320, 240);
        camera.update(600.0, 50.0, 640.0, 100.0, NO_LOOP);
        assert_eq!((camera.x, camera.y), (320.0, 0.0));
    }

    #[test]
    fn a_looping_axis_centers_on_the_target_past_the_maps_edge() {
        let mut camera = Camera2D::new(320, 240);
        // Near the top-left corner of a 640 x 480 map: x wraps, y keeps its clamp.
        camera.update(10.0, 20.0, 640.0, 480.0, (true, false));
        assert_eq!((camera.x, camera.y), (-150.0, 0.0));
        // Near the bottom-right corner, both wrapping.
        camera.update(630.0, 470.0, 640.0, 480.0, (true, true));
        assert_eq!((camera.x, camera.y), (470.0, 350.0));
        // A looping map smaller than the view is not centered either: the view follows.
        camera.update(50.0, 50.0, 160.0, 100.0, (true, true));
        assert_eq!((camera.x, camera.y), (-110.0, -70.0));
        // The widened view of "Extend Map" too, its nominal view in its middle.
        let mut wide = Camera2D::new(320, 240);
        wide.update_extended(10.0, 20.0, 1600.0, 960.0, (400, 240), (true, true));
        assert_eq!((wide.x, wide.y), (-150.0, -100.0));
    }

    #[test]
    fn world_to_screen_rounds_subpixels() {
        let mut camera = Camera2D::new(320, 240);
        camera.x = 10.25;
        camera.y = 0.0;
        assert_eq!(camera.world_to_screen(20.0, 3.5), (10, 4));
        assert_eq!(camera.world_to_screen(20.5, 3.4), (10, 3));
    }

    #[test]
    fn the_rounded_origin_takes_the_nearest_whole_pixel() {
        let mut camera = Camera2D::new(320, 240);
        camera.x = 10.75;
        camera.y = 7.25;
        assert_eq!(camera.rounded_origin(), (11, 7));
        assert_eq!(camera.world_to_screen(0.0, 0.0), (-11, -7));
        camera.x = -10.75;
        camera.y = -7.25;
        assert_eq!(camera.rounded_origin(), (-11, -7));
    }

    #[test]
    fn world_to_screen_f32_keeps_the_fraction() {
        let mut camera = Camera2D::new(320, 240);
        camera.x = 10.25;
        camera.y = 0.5;
        assert_eq!(camera.world_to_screen_f32(20.5, 0.0), (10.25, -0.5));
    }

    #[test]
    fn shifted_cameras_draw_everything_further_along() {
        let camera = camera_at((320.0, 240.0)).shifted((3, -12));
        assert_eq!(camera.world_to_screen(320.0, 240.0), (163, 108));
        assert_eq!(camera.shifted((0, 0)), camera);
    }

    #[test]
    fn a_wider_screen_gets_more_columns_around_the_same_view() {
        let nominal = camera_at((320.0, 240.0));
        // 20:9 over a 4:3 game of 320 x 240: 240 * 20 / 9 = 533 columns, made 534 so that the
        // margins are the same whole number of columns.
        let wide = nominal.with_aspect_extension(20.0 / 9.0, 320, 240);
        assert_eq!((wide.viewport_width, wide.viewport_height), (534, 240));
        // The nominal view stays put on the screen: 107 columns of margin on the left.
        assert_eq!(wide.world_to_screen(160.0, 120.0), (107, 0));
        assert_eq!(wide.y, nominal.y);
    }

    #[test]
    fn a_taller_screen_gets_more_rows_around_the_same_view() {
        let nominal = camera_at((320.0, 240.0));
        // 9:16 over a 4:3 game of 320 x 240: 320 * 16 / 9 = 569 rows, made 570.
        let tall = nominal.with_aspect_extension(9.0 / 16.0, 320, 240);
        assert_eq!((tall.viewport_width, tall.viewport_height), (320, 570));
        assert_eq!(tall.x, nominal.x);
        assert_eq!(tall.world_to_screen(160.0, 120.0), (0, 165));
    }

    #[test]
    fn the_extension_is_an_even_number_of_pixels_on_both_axes() {
        for (width, height) in [(320, 240), (544, 416), (640, 480), (854, 480), (1280, 720)] {
            for aspect in [0.46, 0.5625, 1.0, 1.6, 2.0, 2.1666, 2.3333, 3.2] {
                let (w, h) = Camera2D::extended_size(aspect, width, height);
                assert!(w >= width && h >= height);
                assert_eq!((w - width) % 2, 0, "{width}x{height} at {aspect}: {w} wide");
                assert_eq!(
                    (h - height) % 2,
                    0,
                    "{width}x{height} at {aspect}: {h} high"
                );
            }
        }
    }

    #[test]
    fn the_games_own_shape_and_bad_aspects_change_nothing() {
        let nominal = camera_at((320.0, 240.0));
        for aspect in [4.0 / 3.0, 0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(nominal.with_aspect_extension(aspect, 320, 240), nominal);
        }
        assert_eq!(nominal.with_aspect_extension(2.0, 0, 240).viewport_width, 0);
    }

    #[test]
    fn an_extension_is_never_smaller_than_the_game_and_survives_extremes() {
        let nominal = Camera2D::new(320, 240);
        for aspect in [1e-6, 1e6, f32::MIN_POSITIVE, f32::MAX] {
            let extended = nominal.with_aspect_extension(aspect, 320, 240);
            assert!(extended.viewport_width >= 320 && extended.viewport_height >= 240);
        }
    }

    #[test]
    fn the_extended_view_sticks_to_the_maps_edges() {
        // 320 x 240 game on a 20:9 screen: 534 x 240, 107 columns of margin each side.
        let ext = Camera2D::extended_size(20.0 / 9.0, 320, 240);
        assert_eq!(ext, (534, 240));
        let mut camera = Camera2D::new(320, 240);
        // A 1600 x 960 map, the hero at its far left: the widened view starts at the map's edge.
        camera.update_extended(0.0, 480.0, 1600.0, 960.0, ext, NO_LOOP);
        assert_eq!(
            camera.x, 107.0,
            "the nominal view sits 107 in from the left edge"
        );
        let widened = camera.with_aspect_extension(20.0 / 9.0, 320, 240);
        assert_eq!(widened.x, 0.0);
        // At the far right the widened view ends exactly at the map's edge.
        camera.update_extended(1600.0, 480.0, 1600.0, 960.0, ext, NO_LOOP);
        let widened = camera.with_aspect_extension(20.0 / 9.0, 320, 240);
        assert_eq!(widened.x + 534.0, 1600.0);
        assert_eq!(
            widened.x + 107.0,
            camera.x,
            "phase-locked with the nominal view"
        );
        // Vertically the extension is none, so the usual clamp holds.
        camera.update_extended(800.0, 0.0, 1600.0, 960.0, ext, NO_LOOP);
        assert_eq!(camera.y, 0.0);
    }

    #[test]
    fn a_map_narrower_than_the_extended_view_is_pinned_top_left() {
        let ext = Camera2D::extended_size(20.0 / 9.0, 320, 240);
        let mut camera = Camera2D::new(320, 240);
        // 400 wide < 534: the map sits flush with the widened view's left edge.
        camera.update_extended(100.0, 120.0, 400.0, 240.0, ext, NO_LOOP);
        let widened = camera.with_aspect_extension(20.0 / 9.0, 320, 240);
        assert_eq!(widened.x, 0.0);
        // A map the size of the game's own view, on a tall screen, sits flush with the top.
        let tall = Camera2D::extended_size(9.0 / 16.0, 320, 240);
        camera.update_extended(160.0, 120.0, 320.0, 240.0, tall, NO_LOOP);
        let widened = camera.with_aspect_extension(9.0 / 16.0, 320, 240);
        assert_eq!(widened.y, 0.0);
    }

    #[test]
    fn an_unextended_view_follows_like_update() {
        let mut a = Camera2D::new(320, 240);
        let mut b = Camera2D::new(320, 240);
        a.update(500.0, 400.0, 1600.0, 960.0, NO_LOOP);
        b.update_extended(500.0, 400.0, 1600.0, 960.0, (320, 240), NO_LOOP);
        assert_eq!(a, b);
    }

    #[test]
    fn float_conversions_saturate() {
        assert_eq!(round_to_i32(f32::MAX), i32::MAX);
        assert_eq!(round_to_i32(f32::MIN), i32::MIN);
        assert_eq!(round_to_i32(f32::NAN), 0);
        assert_eq!((floor_to_i32(-0.5), ceil_to_i32(-0.5)), (-1, 0));
        assert_eq!((floor_to_i32(2.5), ceil_to_i32(2.5)), (2, 3));
    }
}
