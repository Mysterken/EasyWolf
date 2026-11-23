//! The map's zoom (command 290, target 2, `wolf_core::screen::MapZoom`)
//! applied to the map layer: Game.exe draws a screen point `p` of the map
//! and its characters at `p + (p - center) × (zoom - 100) / 100`,
//! so the map grows or shrinks around `center` while the
//! pictures and windows keep their size. The host applies this after the
//! scene and before them.
//!
//! Game.exe draws each tile, sprite and panorama image at the zoomed size.
//! Zooming out (below 100 %) does that here too (`ZoomedDraw`): the scene
//! passes rasterize straight into the frame, over the inverse-mapped part of
//! the map the zoomed screen shows, so nothing past the unzoomed screen is
//! black. Zooming in (above 100 %) is still provisional: the finished map layer
//! is scaled instead ([`zoom_layer_filtered`]), sampling the nearest source
//! pixel (or bilinearly).

use crate::camera::Camera2D;
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::parallel::{Split, row_strips};
use crate::scratch;
use crate::texture::{PixelView, Rect, Texture, blit_bilinear, blit_stretched, mix_bilinear};

/// Zoom percentage at which the map is drawn as it is.
const ACTUAL_SIZE: i64 = 100;

/// A map zoom below 100 % drawn directly: the parameters the scene passes take
/// to place each tile quarter, character and panorama image at its zoomed
/// position and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ZoomedDraw {
    /// The zoom's fixed point, in screen pixels.
    center: (i32, i32),
    /// The zoom, `1..=99`.
    percent: i64,
    /// Whether images are sampled bilinearly instead of nearest.
    bilinear: bool,
    /// The frame the map is drawn into.
    screen: (u32, u32),
}

impl ZoomedDraw {
    /// The direct zoomed drawing for `zoom` (`(center, percent)`) on a `screen` frame, or `None`
    /// when the map is not zoomed out (none, 100 % or more: those are not drawn directly).
    /// Percentages below 1 are taken as 1.
    pub(crate) fn new(
        zoom: Option<((i32, i32), i32)>,
        bilinear: bool,
        screen: (u32, u32),
    ) -> Option<Self> {
        let (center, percent) = zoom?;
        let percent = i64::from(percent.max(1));
        (percent < ACTUAL_SIZE).then_some(Self {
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

/// Scales `dest` by `percent / 100` around `center` (screen pixels); a
/// no-op at 100 %. Percentages below 1 are taken as 1.
pub fn apply_map_zoom(dest: &mut FrameBuffer, center: (i32, i32), percent: i32) {
    zoom_layer(dest, center, percent, Color::BLACK);
}

/// [`apply_map_zoom`] showing `outside` where the unzoomed layer ends: a
/// layer drawn on a transparent buffer and composited over others keeps
/// them showing there.
pub fn zoom_layer(dest: &mut FrameBuffer, center: (i32, i32), percent: i32, outside: Color) {
    zoom_layer_filtered(dest, center, percent, outside, false);
}

/// [`zoom_layer`] sampling bilinearly (alpha-weighted, clamped to the layer) when `bilinear` is
/// set, as a game with the bilinear draw mode (`SystemInfo::picture_bilinear`) is drawn; the
/// nearest-pixel path is untouched when it is not.
///
/// A large layer is zoomed in parallel strips of rows.
pub fn zoom_layer_filtered(
    dest: &mut FrameBuffer,
    center: (i32, i32),
    percent: i32,
    outside: Color,
    bilinear: bool,
) {
    let split = Split::for_pixels(dest.pixels.len());
    zoom_layer_in(split, dest, (center, percent), outside, bilinear);
}

/// [`zoom_layer_filtered`] split as `split` says.
fn zoom_layer_in(
    split: Split,
    dest: &mut FrameBuffer,
    (center, percent): ((i32, i32), i32),
    outside: Color,
    bilinear: bool,
) {
    let percent = i64::from(percent.max(1));
    if percent == ACTUAL_SIZE {
        return;
    }
    if bilinear {
        zoom_layer_bilinear(split, dest, (center, percent), outside);
        return;
    }
    let (width, height) = (dest.width as usize, dest.height as usize);
    if width == 0 || height == 0 {
        return;
    }
    let (cx, cy) = (i64::from(center.0), i64::from(center.1));
    let unzoom = |d: usize, c: i64, len: usize| unzoom_nearest(d, c, len, percent);
    // The source column of every destination column, worked out once: the same for every row.
    scratch::with_vec(&scratch::ZOOM_COLUMNS, |columns| {
        columns.extend((0..width).map(|x| unzoom(x, cx, width)));
        // A layer of one color (the cleared screen before the map is drawn) looks the same
        // zoomed, unless the zoom shows past its edge.
        let one_color = dest
            .pixels
            .first()
            .is_some_and(|&first| dest.pixels.iter().all(|&pixel| pixel == first));
        if one_color
            && columns.iter().all(Option::is_some)
            && (0..height).all(|y| unzoom(y, cy, height).is_some())
        {
            return;
        }
        let columns = &*columns;
        scratch::with_copy(dest, |dest, source| {
            row_strips(split, &mut dest.pixels, width, |first_row, strip| {
                let source_y = |y: usize| unzoom(first_row + y, cy, height);
                zoom_nearest_strip(strip, source, &source_y, (columns, outside));
            });
        });
    });
}

/// The source pixel a nearest zoom of `percent` around `c` shows at destination pixel `d` of a
/// layer `len` pixels long: the inverse of `s + (s - c)(z - 100) / 100`, i.e.
/// `c + (d - c) × 100 / z`, floored; `None` off the layer.
fn unzoom_nearest(d: usize, c: i64, len: usize, percent: i64) -> Option<usize> {
    let d = i64::try_from(d).ok()?;
    let s = c + ((d - c) * ACTUAL_SIZE).div_euclid(percent);
    usize::try_from(s).ok().filter(|&s| s < len)
}

/// Whether a zoom of `percent` around `center` shows only pixels of a `screen`-sized layer, never
/// the `outside` past its edge: a layer of one color then looks the same zoomed (nearest or
/// `bilinear`). Both samplings move monotonically with the pixel, so the layer's first and last
/// pixel on each axis decide it.
pub(crate) fn zoom_stays_on_layer(
    screen: (u32, u32),
    center: (i32, i32),
    percent: i32,
    bilinear: bool,
) -> bool {
    let percent = i64::from(percent.max(1));
    let axis = |len: u32, c: i32| {
        let (len, c) = (len as usize, i64::from(c));
        let shows = |d: usize| {
            if bilinear {
                zoom_taps(d, c, len, percent).is_some()
            } else {
                unzoom_nearest(d, c, len, percent).is_some()
            }
        };
        len == 0 || (shows(0) && shows(len - 1))
    };
    axis(screen.0, center.0) && axis(screen.1, center.1)
}

/// The rows of `strip` (rows of `source`'s width) of a nearest zoom of `source`: row `y` of the
/// strip shows source row `source_y(y)` (`None` past the layer) through the source column of each
/// destination column. A row showing the same source row as the one before it is copied from it,
/// not worked out again.
fn zoom_nearest_strip(
    strip: &mut [Color],
    source: &FrameBuffer,
    source_y: &dyn Fn(usize) -> Option<usize>,
    (columns, outside): (&[Option<usize>], Color),
) {
    let width = source.width as usize;
    let mut previous: Option<Option<usize>> = None;
    for y in 0..strip.len() / width.max(1) {
        let shown_y = source_y(y);
        let row = y * width..(y + 1) * width;
        if y > 0 && previous == Some(shown_y) {
            strip.copy_within((y - 1) * width..row.start, row.start);
            continue;
        }
        previous = Some(shown_y);
        let shown = shown_y.and_then(|sy| source.pixels.get(sy * width..(sy + 1) * width));
        for (pixel, column) in strip[row].iter_mut().zip(columns) {
            *pixel = shown
                .zip(*column)
                .and_then(|(source_row, sx)| source_row.get(sx).copied())
                .unwrap_or(outside);
        }
    }
}

/// The two source indices and the weight (`0..=256`) of the second that destination pixel `d`
/// blends under a zoom of `percent` around `c`, or `None` where the zoom shows past the layer's
/// `len` pixels. The pixel's center maps to `c + (d + 0.5 - c) * 100 / percent` in source space.
fn zoom_taps(d: usize, c: i64, len: usize, percent: i64) -> Option<(usize, usize, u32)> {
    let d = i64::try_from(d).ok()?;
    let len = i64::try_from(len).ok()?;
    // The source position `p`, as `centered / (2 * percent)`.
    let centered = 2 * c * percent + (2 * d + 1 - 2 * c) * ACTUAL_SIZE;
    let denominator = 2 * percent;
    if centered < 0 || centered >= len * denominator {
        return None;
    }
    // Sample positions sit on pixel centers: the taps straddle `p - 0.5`.
    let shifted = centered - percent;
    let floor = shifted.div_euclid(denominator);
    let weight = u32::try_from(shifted.rem_euclid(denominator) * 256 / denominator).ok()?;
    let clamp = |value: i64| usize::try_from(value.clamp(0, len - 1)).ok();
    Some((clamp(floor)?, clamp(floor + 1)?, weight))
}

/// The two source indices and the weight of the second a destination column or row of a
/// bilinear zoom blends ([`zoom_taps`]); `None` past the layer.
pub(crate) type ZoomTap = Option<(usize, usize, u32)>;

/// [`zoom_layer`] with bilinear sampling.
fn zoom_layer_bilinear(
    split: Split,
    dest: &mut FrameBuffer,
    (center, percent): ((i32, i32), i64),
    outside: Color,
) {
    let (width, height) = (dest.width as usize, dest.height as usize);
    if width == 0 || height == 0 {
        return;
    }
    let (cx, cy) = (i64::from(center.0), i64::from(center.1));
    scratch::with_vec(&scratch::ZOOM_TAPS, |columns| {
        scratch::with_vec(&scratch::ZOOM_TAPS, |rows| {
            columns.extend((0..width).map(|x| zoom_taps(x, cx, width, percent)));
            rows.extend((0..height).map(|y| zoom_taps(y, cy, height, percent)));
            zoom_bilinear_with_taps(split, dest, (columns, rows), outside);
        });
    });
}

/// [`zoom_layer_bilinear`] with the taps of every destination column and row worked out.
fn zoom_bilinear_with_taps(
    split: Split,
    dest: &mut FrameBuffer,
    (columns, rows): (&[ZoomTap], &[ZoomTap]),
    outside: Color,
) {
    let width = dest.width as usize;
    // A layer of one color mixes to itself wherever the zoom stays on the layer, so it is only
    // filled (no copy of the layer is made), and left alone when the zoom shows nothing past it
    // or `outside` is that color too.
    if let Some(&first) = dest.pixels.first()
        && dest.pixels.iter().all(|&pixel| pixel == first)
    {
        let on_layer = columns.iter().all(Option::is_some) && rows.iter().all(Option::is_some);
        if first == outside || on_layer {
            return;
        }
        for (dest_row, row) in dest.pixels.chunks_exact_mut(width).zip(rows) {
            for (pixel, column) in dest_row.iter_mut().zip(columns) {
                *pixel = if row.is_some() && column.is_some() {
                    first
                } else {
                    outside
                };
            }
        }
        return;
    }
    scratch::with_copy(dest, |dest, source| {
        mix_zoomed_rows(split, dest, source, (columns, rows), outside);
    });
}

/// The rows of a bilinear zoom of `source` written into `dest` (the same size), split as `split`
/// says.
fn mix_zoomed_rows(
    split: Split,
    dest: &mut FrameBuffer,
    source: &FrameBuffer,
    taps: (&[ZoomTap], &[ZoomTap]),
    outside: Color,
) {
    let width = dest.width as usize;
    row_strips(split, &mut dest.pixels, width, |first_row, strip| {
        mix_zoomed_strip(strip, first_row, source, taps, outside);
    });
}

/// The rows of `strip`, from row `first_row` of the layer on, of [`mix_zoomed_rows`].
fn mix_zoomed_strip(
    strip: &mut [Color],
    first_row: usize,
    source: &FrameBuffer,
    (columns, rows): (&[ZoomTap], &[ZoomTap]),
    outside: Color,
) {
    let width = source.width as usize;
    let rows = rows.get(first_row..).unwrap_or_default();
    for (dest_row, row) in strip.chunks_exact_mut(width.max(1)).zip(rows) {
        let Some((y0, y1, wy)) = *row else {
            dest_row.fill(outside);
            continue;
        };
        let (row0, row1) = (
            &source.pixels[y0 * width..(y0 + 1) * width],
            &source.pixels[y1 * width..(y1 + 1) * width],
        );
        for (pixel, column) in dest_row.iter_mut().zip(columns) {
            *pixel = match *column {
                Some((x0, x1, wx)) => mix_taps([row0[x0], row0[x1], row1[x0], row1[x1]], (wx, wy)),
                None => outside,
            };
        }
    }
}

/// [`mix_bilinear`] of four taps, with the cases it opens with answered without building its tap
/// array: four equal taps (most of a flat layer) and four transparent ones (whatever color they
/// carry) that mix to `TRANSPARENT`.
fn mix_taps([t00, t10, t01, t11]: [Color; 4], weights: (u32, u32)) -> Color {
    let packed = t00.to_u32_rgba();
    if packed == t10.to_u32_rgba() && packed == t01.to_u32_rgba() && packed == t11.to_u32_rgba() {
        t00
    } else if (t00.a | t10.a | t01.a | t11.a) == 0 {
        Color::TRANSPARENT
    } else {
        mix_bilinear([t00, t10, t01, t11], weights)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A 4 x 4 buffer whose pixel `(x, y)` has red `x` and green `y`.
    fn grid() -> FrameBuffer {
        let mut fb = FrameBuffer::new(4, 4);
        for y in 0..4u8 {
            for x in 0..4u8 {
                fb.set_pixel(i32::from(x), i32::from(y), Color::rgb(x, y, 0));
            }
        }
        fb
    }

    fn at(fb: &FrameBuffer, x: u32, y: u32) -> (u8, u8) {
        let c = fb.get_pixel(x, y).unwrap();
        (c.r, c.g)
    }

    #[test]
    fn actual_size_leaves_the_map_alone() {
        let mut fb = grid();
        apply_map_zoom(&mut fb, (2, 2), 100);
        assert_eq!(fb, grid());
    }

    #[test]
    fn zooming_in_doubles_around_the_center() {
        // TitleMap event 0: 200 % around the screen center.
        let mut fb = grid();
        apply_map_zoom(&mut fb, (2, 2), 200);
        let row: Vec<_> = (0..4).map(|x| at(&fb, x, 2)).collect();
        assert_eq!(row, [(1, 2), (1, 2), (2, 2), (2, 2)]);
        assert_eq!(at(&fb, 0, 0), (1, 1));
        assert_eq!(at(&fb, 3, 3), (2, 2));
    }

    #[test]
    fn zooming_out_leaves_black_beyond_the_screen() {
        let mut fb = grid();
        apply_map_zoom(&mut fb, (0, 0), 50);
        assert_eq!(at(&fb, 1, 1), (2, 2));
        assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK));
        // Below 1 % is 1 %: everything but the center pixel is off-screen.
        let mut fb = grid();
        apply_map_zoom(&mut fb, (0, 0), -7);
        assert_eq!(at(&fb, 0, 0), (0, 0));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::BLACK));
    }

    #[test]
    fn a_one_color_layer_zoomed_in_stays_one_color_and_zoomed_out_shows_the_edge() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.clear(Color::rgb(9, 9, 9));
        apply_map_zoom(&mut fb, (2, 2), 300);
        assert!(fb.pixels.iter().all(|&pixel| pixel == Color::rgb(9, 9, 9)));
        apply_map_zoom(&mut fb, (0, 0), 50);
        assert_eq!(fb.get_pixel(1, 1), Some(Color::rgb(9, 9, 9)));
        assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK));
    }

    #[test]
    fn rows_that_show_one_source_row_are_equal() {
        let mut fb = grid();
        apply_map_zoom(&mut fb, (0, 0), 400);
        // At 400 % around the corner, every 4 rows show one source row.
        for y in 0..4 {
            let row: Vec<_> = (0..4).map(|x| at(&fb, x, y)).collect();
            assert_eq!(row, [(0, 0); 4]);
        }
    }

    #[test]
    fn bilinear_zoom_blends_where_nearest_repeats() {
        let source = grid();
        let mut nearest = source.clone();
        zoom_layer_filtered(&mut nearest, (0, 0), 200, Color::BLACK, false);
        let mut smooth = source.clone();
        zoom_layer_filtered(&mut smooth, (0, 0), 200, Color::BLACK, true);
        // Nearest doubles every pixel; bilinear steps by halves between the centers.
        assert_eq!(at(&nearest, 1, 0), (0, 0));
        assert_eq!(at(&nearest, 2, 0), (1, 0));
        assert_eq!(at(&smooth, 0, 0), (0, 0));
        assert_eq!(at(&smooth, 1, 0), (0, 0));
        assert_eq!(at(&smooth, 2, 0), (1, 0));
        assert_eq!(at(&smooth, 3, 0), (1, 0));
        let mut nearest_zoom = source.clone();
        zoom_layer(&mut nearest_zoom, (0, 0), 200, Color::BLACK);
        assert_eq!(nearest, nearest_zoom, "false is the unchanged nearest path");
        // The center between two source pixels of a 3x zoom is their mean.
        let mut third = source;
        zoom_layer_filtered(&mut third, (0, 0), 300, Color::BLACK, true);
        assert_eq!(at(&third, 3, 0), (1, 0));
    }

    #[test]
    fn bilinear_zoom_shows_the_outside_color_past_the_layer() {
        let mut fb = grid();
        zoom_layer_filtered(&mut fb, (0, 0), 50, Color::BLACK, true);
        assert_eq!(fb.get_pixel(3, 3), Some(Color::BLACK));
    }

    /// The bilinear zoom as the plain per-pixel definition: every pixel mixes its four taps.
    fn bilinear_reference(
        source: &FrameBuffer,
        center: (i32, i32),
        percent: i64,
        outside: Color,
    ) -> FrameBuffer {
        let (width, height) = (source.width as usize, source.height as usize);
        let mut out = source.clone();
        for y in 0..height {
            for x in 0..width {
                let taps = zoom_taps(y, i64::from(center.1), height, percent).zip(zoom_taps(
                    x,
                    i64::from(center.0),
                    width,
                    percent,
                ));
                out.pixels[y * width + x] = match taps {
                    Some(((y0, y1, wy), (x0, x1, wx))) => {
                        let at = |sx: usize, sy: usize| source.pixels[sy * width + sx];
                        mix_bilinear([at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)], (wx, wy))
                    }
                    None => outside,
                };
            }
        }
        out
    }

    #[test]
    fn a_bilinear_zoom_of_one_color_equals_the_per_pixel_definition() {
        let paint = Color::rgba(200, 40, 90, 255);
        for color in [paint, Color::TRANSPARENT, Color::BLACK] {
            for (center, percent) in [((3, 2), 50), ((0, 0), 150), ((9, 9), 200), ((-4, 20), 70)] {
                for outside in [Color::BLACK, Color::TRANSPARENT, paint] {
                    let mut layer = FrameBuffer::new(8, 6);
                    layer.pixels.fill(color);
                    let want = bilinear_reference(&layer, center, percent, outside);
                    zoom_layer_filtered(
                        &mut layer,
                        center,
                        i32::try_from(percent).unwrap(),
                        outside,
                        true,
                    );
                    assert!(
                        layer.pixels == want.pixels,
                        "{color:?} {center:?} {percent} {outside:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_bilinear_zoom_of_a_varied_layer_equals_the_per_pixel_definition() {
        for (center, percent) in [((3, 2), 50), ((0, 0), 150), ((7, 5), 300), ((-4, 20), 70)] {
            let mut layer = grid();
            layer.pixels[5] = Color::rgba(9, 9, 9, 0);
            layer.pixels[6] = Color::rgba(90, 20, 200, 77);
            let want = bilinear_reference(&layer, center, percent, Color::TRANSPARENT);
            zoom_layer_filtered(
                &mut layer,
                center,
                i32::try_from(percent).unwrap(),
                Color::TRANSPARENT,
                true,
            );
            assert!(layer.pixels == want.pixels, "{center:?} {percent}");
        }
    }

    /// A direct zoom of `percent` around `center` on a 1280 x 720 screen.
    fn direct(center: (i32, i32), percent: i32) -> ZoomedDraw {
        ZoomedDraw::new(Some((center, percent)), false, (1280, 720)).unwrap()
    }

    #[test]
    fn only_a_zoom_out_is_drawn_directly() {
        let draw = |zoom| ZoomedDraw::new(zoom, false, (8, 8));
        assert_eq!(draw(None), None);
        assert_eq!(draw(Some(((0, 0), 100))), None);
        assert_eq!(draw(Some(((0, 0), 200))), None);
        assert!(draw(Some(((0, 0), 99))).is_some());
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
    fn the_parallel_zooms_match_the_sequential_ones_byte_for_byte() {
        use crate::parallel::{LARGE, noise_frame};
        let frame = noise_frame(LARGE.0, LARGE.1, 11);
        for (percent, center, bilinear) in [
            (50, (200, 130), false),
            (150, (10, 250), false),
            (73, (419, 0), true),
            (250, (200, 130), true),
        ] {
            let (mut sequential, mut parallel) = (frame.clone(), frame.clone());
            let outside = Color::rgb(1, 2, 3);
            zoom_layer_in(
                Split::Sequential,
                &mut sequential,
                (center, percent),
                outside,
                bilinear,
            );
            zoom_layer_in(
                Split::Parallel,
                &mut parallel,
                (center, percent),
                outside,
                bilinear,
            );
            assert!(
                sequential == parallel,
                "{percent} % at {center:?}, bilinear {bilinear}"
            );
            assert!(sequential != frame, "the zoom changed the layer");
            let mut public = frame.clone();
            zoom_layer_filtered(&mut public, center, percent, outside, bilinear);
            assert!(public == parallel, "{percent} % public");
        }
    }

    #[test]
    fn a_zoom_in_around_a_point_on_the_layer_stays_on_it_and_one_around_a_far_point_does_not() {
        for bilinear in [false, true] {
            for (center, percent, on_layer) in [
                ((4, 4), 200, true),
                ((0, 0), 300, true),
                ((7, 7), 150, true),
                ((4, 4), 100, true),
                // Zoomed out, the layer's own edge shows.
                ((4, 4), 50, false),
                ((-100, -100), 200, false),
                ((300, 4), 200, false),
            ] {
                assert_eq!(
                    zoom_stays_on_layer((8, 8), center, percent, bilinear),
                    on_layer,
                    "{center:?} {percent} bilinear {bilinear}"
                );
                // The helper names exactly the zooms that leave a layer of one color alone.
                let mut fb = FrameBuffer::new(8, 8);
                fb.clear(Color::rgb(9, 9, 9));
                zoom_layer_filtered(&mut fb, center, percent, Color::BLACK, bilinear);
                let unchanged = fb.pixels.iter().all(|&pixel| pixel == Color::rgb(9, 9, 9));
                assert_eq!(
                    unchanged, on_layer,
                    "{center:?} {percent} bilinear {bilinear}"
                );
            }
        }
    }
}
