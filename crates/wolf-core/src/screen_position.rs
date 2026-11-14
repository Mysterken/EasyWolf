//! Command 124's map-position sub-modes that convert between screen pixels
//! and map tiles, zoom aware (Game.exe 3.733 handler, spec
//! `native_click_move_trace.md` section 6).
//!
//! The sub-mode is the header's bits 16..24 ([`SubMode`]). Game.exe does its
//! pixel math in 32-bit integers and the zoom in `double`s, truncating a
//! `double` with `CVTTSD2SI` (out of range gives `i32::MIN`), so these
//! functions wrap where it wraps.

use crate::map_info::MapInfo;
use crate::screen::MapZoom;

/// The sub-modes of the map-position source that need the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubMode {
    /// `0x16`: screen X of a tile's centre (or half tile's, see
    /// [`ScreenSpace::tile_to_screen`]).
    TileToScreenX,
    /// `0x17`: screen Y of a tile's centre.
    TileToScreenY,
    /// `0x98`: the tile X under a screen point.
    TileX,
    /// `0x99`: the tile Y under a screen point.
    TileY,
    /// `0x9a`: the half-tile X under a screen point.
    HalfTileX,
    /// `0x9b`: the half-tile Y under a screen point.
    HalfTileY,
    /// `0xa1`: the world pixel X under a screen point.
    WorldX,
    /// `0xa2`: the world pixel Y under a screen point.
    WorldY,
}

impl SubMode {
    /// The sub-mode with the 8-bit code `code` (`(header >> 16) & 0xFF`);
    /// `None` for the others (`0..=10` are the tile reads of
    /// `info_value`).
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0x16 => Self::TileToScreenX,
            0x17 => Self::TileToScreenY,
            0x98 => Self::TileX,
            0x99 => Self::TileY,
            0x9a => Self::HalfTileX,
            0x9b => Self::HalfTileY,
            0xa1 => Self::WorldX,
            0xa2 => Self::WorldY,
            _ => return None,
        })
    }
}

/// Everything the conversions read: Game.exe's tile size, map
/// size, camera, and the zoom centre and percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSpace {
    /// Tile size in pixels.
    pub tile_size: i32,
    /// Map size in tiles.
    pub map_size: (i32, i32),
    /// The camera's top-left corner on the map in pixels (Game.exe keeps it
    /// times four and reads `trunc(camera / 4)`).
    pub camera: (i32, i32),
    /// The point of the game's screen the zoom is centered on, in pixels.
    pub zoom_center: (i32, i32),
    /// The zoom magnification in percent.
    pub zoom_percent: i32,
}

/// `CVTTSD2SI`: truncation toward zero, `i32::MIN` ("integer indefinite")
/// for NaN and values that do not fit.
fn truncate(value: f64) -> i32 {
    if value.is_nan() || value <= -2_147_483_649.0 || value >= 2_147_483_648.0 {
        i32::MIN
    } else {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "the range check above keeps the value inside `i32`, so the cast only drops the fraction"
        )]
        let truncated = value as i32;
        truncated
    }
}

/// `(a - sign) >> 1` with `sign = a >> 31` (0 or -1): `a / 2` toward zero.
fn half_toward_zero(a: i32) -> i32 {
    a.wrapping_sub(a >> 31) >> 1
}

impl ScreenSpace {
    /// Reads the tile size, map size, camera and zoom from `map` and `zoom`.
    pub fn new(map: &MapInfo, zoom: &MapZoom) -> Self {
        Self {
            tile_size: map.tile_size,
            map_size: map.size,
            camera: map.camera,
            zoom_center: zoom.center(),
            zoom_percent: zoom.percent(),
        }
    }

    fn scale(&self) -> f64 {
        f64::from(self.zoom_percent) / 100.0
    }

    /// Screen pixel `(sx, sy)` to world pixel: the
    /// inverse of the zoom, plus the camera, wrapped into the map by the
    /// signed `IDIV` remainder. `None` when the map or tile has no size
    /// (the `IDIV` would trap).
    pub fn world_pixel(&self, sx: i32, sy: i32) -> Option<(i32, i32)> {
        let scale = self.scale();
        let axis = |screen: i32, camera: i32, center: i32, tiles: i32| {
            let span = tiles.wrapping_mul(self.tile_size);
            let zoomed =
                truncate(f64::from(screen.wrapping_sub(center)) / scale + f64::from(center));
            camera
                .wrapping_add(zoomed)
                .wrapping_add(span)
                .checked_rem(span)
        };
        Some((
            axis(sx, self.camera.0, self.zoom_center.0, self.map_size.0)?,
            axis(sy, self.camera.1, self.zoom_center.1, self.map_size.1)?,
        ))
    }

    /// The value `mode` reads for the screen point `(sx, sy)`; `None` for
    /// the tile-to-screen modes and when the division traps.
    pub fn read_screen_point(&self, mode: SubMode, sx: i32, sy: i32) -> Option<i32> {
        let (wx, wy) = self.world_pixel(sx, sy)?;
        let half_tile = half_toward_zero(self.tile_size);
        match mode {
            SubMode::TileX => wx.checked_div(self.tile_size),
            SubMode::TileY => wy.checked_div(self.tile_size),
            SubMode::HalfTileX => wx.checked_div(half_tile),
            SubMode::HalfTileY => wy.checked_div(half_tile),
            SubMode::WorldX => Some(wx),
            SubMode::WorldY => Some(wy),
            SubMode::TileToScreenX | SubMode::TileToScreenY => None,
        }
    }

    /// Tile `(x, y)` to its centre on the screen under the zoom.
    /// `half_units` is the header's `0x20` bit: the
    /// inputs are half tiles (so the result is the half tile's centre),
    /// otherwise tiles. No loop wrapping is applied.
    pub fn tile_to_screen(&self, half_units: bool, x: i32, y: i32) -> (i32, i32) {
        let unit = if half_units {
            self.tile_size
        } else {
            self.tile_size.wrapping_mul(2)
        };
        let scale = self.scale();
        let axis = |tile: i32, camera: i32, center: i32| {
            let origin = half_toward_zero(unit.wrapping_mul(tile));
            let relative = origin
                .wrapping_sub(camera)
                .wrapping_sub(center)
                .wrapping_add(unit / 4);
            truncate(f64::from(relative) * scale + f64::from(center))
        };
        (
            axis(x, self.camera.0, self.zoom_center.0),
            axis(y, self.camera.1, self.zoom_center.1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 x 15 map of 32 px tiles (640 x 480 px), camera (64, 32), no zoom.
    fn space() -> ScreenSpace {
        ScreenSpace {
            tile_size: 32,
            map_size: (20, 15),
            camera: (64, 32),
            zoom_center: (0, 0),
            zoom_percent: 100,
        }
    }

    fn zoomed(percent: i32) -> ScreenSpace {
        ScreenSpace {
            zoom_center: (160, 120),
            zoom_percent: percent,
            ..space()
        }
    }

    #[test]
    fn sub_mode_codes_are_eight_bits_wide() {
        assert_eq!(SubMode::from_code(0x16), Some(SubMode::TileToScreenX));
        assert_eq!(SubMode::from_code(0x98), Some(SubMode::TileX));
        assert_eq!(SubMode::from_code(0xa2), Some(SubMode::WorldY));
        // The old four-bit reading of 0x162000 was "6": not a sub-mode.
        assert_eq!(SubMode::from_code(6), None);
        assert_eq!(SubMode::from_code(0xa3), None);
    }

    #[test]
    fn screen_point_is_the_camera_plus_the_point() {
        let s = space();
        assert_eq!(s.world_pixel(100, 70), Some((164, 102)));
        assert_eq!(s.read_screen_point(SubMode::TileX, 100, 70), Some(5));
        assert_eq!(s.read_screen_point(SubMode::TileY, 100, 70), Some(3));
        assert_eq!(s.read_screen_point(SubMode::HalfTileX, 100, 70), Some(10));
        assert_eq!(s.read_screen_point(SubMode::HalfTileY, 100, 70), Some(6));
        assert_eq!(s.read_screen_point(SubMode::WorldX, 100, 70), Some(164));
        assert_eq!(s.read_screen_point(SubMode::WorldY, 100, 70), Some(102));
    }

    #[test]
    fn screen_point_wraps_into_the_map() {
        let s = ScreenSpace {
            camera: (630, 470),
            ..space()
        };
        // 630 + 30 = 660 -> 20; 470 + 20 = 490 -> 10.
        assert_eq!(s.world_pixel(30, 20), Some((20, 10)));
        // A point left of the screen with the camera at 0 wraps backwards.
        let s = ScreenSpace {
            camera: (0, 0),
            ..space()
        };
        assert_eq!(s.world_pixel(-10, -10), Some((630, 470)));
    }

    #[test]
    fn screen_point_undoes_the_zoom_around_its_centre() {
        // Zoom 200 about (160, 120): screen 200 shows the world pixel
        // (200 - 160) / 2 + 160 = 180 from the camera.
        let s = zoomed(200);
        assert_eq!(s.world_pixel(200, 120), Some((64 + 180, 32 + 120)));
        assert_eq!(s.world_pixel(0, 0), Some((64 + 80, 32 + 60)));
        // Zoom 50: (0 - 160) / 0.5 + 160 = -160.
        assert_eq!(
            zoomed(50).world_pixel(0, 120),
            Some((64 - 160 + 640, 32 + 120))
        );
    }

    #[test]
    fn screen_point_truncates_the_sum_toward_zero() {
        // (101 - 160) / 2 + 160 = 130.5 -> 130.
        assert_eq!(
            zoomed(200).world_pixel(101, 120),
            Some((64 + 130, 32 + 120))
        );
        // Zoom 300: (-1000 - 160) / 3 + 160 = -226.67 -> -226, not -227.
        assert_eq!(
            zoomed(300).world_pixel(-1000, 120),
            Some((64 - 226 + 640, 32 + 120))
        );
    }

    #[test]
    fn screen_point_of_an_empty_map_reads_nothing() {
        let s = ScreenSpace {
            map_size: (0, 0),
            ..space()
        };
        assert_eq!(s.world_pixel(10, 10), None);
        let s = ScreenSpace {
            tile_size: 0,
            ..space()
        };
        assert_eq!(s.read_screen_point(SubMode::TileX, 10, 10), None);
    }

    #[test]
    fn zero_zoom_gives_the_integer_indefinite() {
        let s = ScreenSpace {
            zoom_percent: 0,
            ..zoomed(0)
        };
        // x / 0.0 = inf -> CVTTSD2SI gives i32::MIN; added to the camera.
        let (wx, _) = s.world_pixel(300, 120).expect("in range");
        assert_eq!(wx, (64i32.wrapping_add(i32::MIN).wrapping_add(640)) % 640);
    }

    #[test]
    fn tile_centre_on_the_screen_follows_the_camera() {
        let s = space();
        // Tile (5, 3) spans world 160..192 x 96..128: centre (176, 112),
        // less the camera (64, 32).
        assert_eq!(s.tile_to_screen(false, 5, 3), (112, 80));
        // In half tiles, (10, 6) is the half tile centred at (168, 104).
        assert_eq!(s.tile_to_screen(true, 10, 6), (104, 72));
    }

    #[test]
    fn tile_centre_on_the_screen_follows_the_zoom() {
        // The inverse of `world_pixel`: screen 64 shows world 176 at zoom
        // 200 about (160, 120).
        let s = zoomed(200);
        assert_eq!(s.tile_to_screen(false, 5, 3), (64, 40));
        let (wx, wy) = s.world_pixel(64, 40).expect("in range");
        assert_eq!((wx, wy), (176, 112));
    }

    #[test]
    fn negative_tiles_halve_toward_zero() {
        let s = ScreenSpace {
            camera: (0, 0),
            ..space()
        };
        // unit 64 * -1 = -64 -> -32, + 16 = -16.
        assert_eq!(s.tile_to_screen(false, -1, -1), (-16, -16));
        // An odd product: 31 * -1 (half units) = -31 -> -15, + 7 = -8.
        let odd = ScreenSpace {
            tile_size: 31,
            camera: (0, 0),
            ..space()
        };
        assert_eq!(odd.tile_to_screen(true, -1, -1), (-8, -8));
    }
}
