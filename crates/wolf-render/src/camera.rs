//! 2D viewport camera with map boundary clamping.

/// A viewport of `viewport_width` x `viewport_height` pixels whose top-left
/// corner sits at world position `(x, y)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera2D {
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub x: f32,
    pub y: f32,
}

impl Camera2D {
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
    /// is smaller than the viewport, the map is centered instead.
    pub fn update(&mut self, target_x: f32, target_y: f32, map_width_px: f32, map_height_px: f32) {
        self.x = follow_axis(target_x, self.viewport_width as f32, map_width_px);
        self.y = follow_axis(target_y, self.viewport_height as f32, map_height_px);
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

    /// Rounds a world position to integer screen coordinates.
    pub fn world_to_screen(&self, world_x: f32, world_y: f32) -> (i32, i32) {
        (
            round_to_i32(world_x - self.x),
            round_to_i32(world_y - self.y),
        )
    }
}

fn follow_axis(target: f32, viewport: f32, map: f32) -> f32 {
    if map <= viewport {
        -(viewport - map) / 2.0
    } else {
        (target - viewport / 2.0).clamp(0.0, map - viewport)
    }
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

    /// A 320 x 240 viewport over a 640 x 480 map.
    fn camera_at(target: (f32, f32)) -> Camera2D {
        let mut camera = Camera2D::new(320, 240);
        camera.update(target.0, target.1, 640.0, 480.0);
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
    fn centers_a_map_smaller_than_the_viewport() {
        let mut camera = Camera2D::new(320, 240);
        camera.update(50.0, 50.0, 160.0, 240.0);
        // Narrower: centered with a margin; equal height: flush.
        assert_eq!((camera.x, camera.y), (-80.0, 0.0));
        assert_eq!(camera.world_to_screen(0.0, 0.0), (80, 0));
    }

    #[test]
    fn mixes_clamping_and_centering_per_axis() {
        let mut camera = Camera2D::new(320, 240);
        camera.update(600.0, 50.0, 640.0, 100.0);
        assert_eq!((camera.x, camera.y), (320.0, -70.0));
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
    fn shifted_cameras_draw_everything_further_along() {
        let camera = camera_at((320.0, 240.0)).shifted((3, -12));
        assert_eq!(camera.world_to_screen(320.0, 240.0), (163, 108));
        assert_eq!(camera.shifted((0, 0)), camera);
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
