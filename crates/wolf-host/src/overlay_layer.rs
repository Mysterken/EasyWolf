//! A window-sized transparent pixel layer the overlay is drawn into, and the rectangles of it
//! that changed.
//!
//! The layer's pixels are **premultiplied**: each color channel already multiplied by the
//! pixel's alpha, so a GPU blends the layer with `One, OneMinusSrcAlpha` and a CPU presenter adds
//! it to the dimmed pixel under it, neither dividing by the alpha. The settings modal's renderer
//! draws premultiplied pixels and hands them over as they are ([`OverlayLayer::update_slice`]);
//! the badge and the gamepad draw straight-alpha colors with an [`OverlayCanvas`], and the few
//! rectangles they cover are converted once drawn ([`OverlayLayer::update`]).
//!
//! The overlay (the HUD badge, the gear, the settings modal) is small most of the time, so a
//! presenter should not touch every window pixel for it: [`OverlayLayer::update`] clears and
//! redraws only the rectangles the overlay occupies now or occupied on the previous update, and
//! reports them. A GPU presenter keeps the [`OverlayLayer::revision`] its texture holds, uploads
//! what [`OverlayLayer::upload_since`] asks for (nothing while the layer stands still) and draws
//! the layer over the game while [`OverlayLayer::drawn`] is not empty; a CPU presenter blends
//! those rectangles onto its buffer.

use std::sync::atomic::{AtomicU64, Ordering};

use wolf_render::Color;
use wolf_render::overlay::{HudBounds, OverlayCanvas};

/// A rectangle of the layer in window pixels, always inside it and never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerRect {
    /// The left edge, in window pixels.
    pub x: u32,
    /// The top edge, in window pixels.
    pub y: u32,
    /// The width, in window pixels.
    pub width: u32,
    /// The height, in window pixels.
    pub height: u32,
}

impl LayerRect {
    /// `bounds` clipped to a `width` x `height` layer; `None` when nothing of it is inside.
    fn clip(bounds: HudBounds, width: u32, height: u32) -> Option<Self> {
        let left = i64::from(bounds.x).max(0);
        let top = i64::from(bounds.y).max(0);
        let right = (i64::from(bounds.x) + i64::from(bounds.width)).min(i64::from(width));
        let bottom = (i64::from(bounds.y) + i64::from(bounds.height)).min(i64::from(height));
        if right <= left || bottom <= top {
            return None;
        }
        Some(Self {
            x: u32::try_from(left).ok()?,
            y: u32::try_from(top).ok()?,
            width: u32::try_from(right - left).ok()?,
            height: u32::try_from(bottom - top).ok()?,
        })
    }

    /// Whether `other` lies entirely inside this rectangle.
    fn contains(self, other: Self) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && other.x + other.width <= self.x + self.width
            && other.y + other.height <= self.y + self.height
    }

    fn full(width: u32, height: u32) -> Option<Self> {
        Self::clip(
            HudBounds {
                x: 0,
                y: 0,
                width,
                height,
            },
            width,
            height,
        )
    }
}

/// Adds `rect` to `rects` unless one of them already holds it, and drops the ones `rect` holds: a
/// pixel is cleared and uploaded once however many regions cover it.
fn push_uncovered(rects: &mut Vec<LayerRect>, rect: LayerRect) {
    if rects.iter().any(|held| held.contains(rect)) {
        return;
    }
    rects.retain(|held| !rect.contains(*held));
    rects.push(rect);
}

/// The most pixels a layer holds (a 16K screen); a larger window gets no overlay rather than an
/// allocation that could fail.
const MAX_PIXELS: usize = 8192 * 8192;

/// The next revision to hand out. One counter for every layer, so a layer made anew never repeats
/// a revision a presenter has already uploaded from the one it replaces.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// What a copy of the layer (a GPU texture) needs to match it, see [`OverlayLayer::upload_since`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerUpload<'a> {
    /// The copy holds these pixels already.
    Current,
    /// The copy is one change behind: these rectangles bring it up to date.
    Changed(&'a [LayerRect]),
    /// The copy holds nothing of use, or missed a change: every pixel is needed.
    Whole,
}

/// A drawer on its way in or out. The layer holds it where it ends up, and a presenter draws it
/// from there: black of alpha `dim` over the whole screen, then the layer's pixels from column
/// `left` on, `offset` pixels to the right of their place, cut at the screen's edge. The columns
/// before `left` are not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerSlide {
    /// The first column of the layer that is drawn.
    pub left: u32,
    /// How far right of its place it is drawn, in pixels.
    pub offset: u32,
    /// The alpha of the black under it, over the whole screen.
    pub dim: u8,
}

/// See the [module](self).
#[derive(Debug, Default)]
pub struct OverlayLayer {
    /// How the pixels are drawn, see [`Self::slide`].
    slide: Option<LayerSlide>,
    width: u32,
    height: u32,
    pixels: Vec<Color>,
    /// Where the overlay is now.
    drawn: Vec<LayerRect>,
    /// What changed on the last update: where the overlay is now and where it was.
    dirty: Vec<LayerRect>,
    /// Stamps the pixels and size as they are now; `0` before the first change.
    revision: u64,
    /// The revision [`Self::dirty`] is a change from.
    previous_revision: u64,
}

impl OverlayLayer {
    /// Creates an empty layer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Gives back the pixels, a window's worth of them: the layer is empty until the next
    /// update, which makes them again and reports all of it as dirty.
    pub fn release(&mut self) {
        if !self.pixels.is_empty() {
            *self = Self {
                revision: self.revision,
                ..Self::default()
            };
            self.stamp();
        }
    }

    /// Redraws the overlay on a `width` x `height` layer. `regions` are the window rectangles
    /// `draw` writes into, and `draw` must stay inside them: only they and the regions of the
    /// previous update are cleared first. A change of size starts over with the whole layer.
    pub fn update(
        &mut self,
        width: u32,
        height: u32,
        regions: &[HudBounds],
        draw: impl FnOnce(&mut OverlayCanvas<'_>),
    ) {
        self.update_with_font(width, height, regions, None, draw);
    }

    /// Like [`Self::update`], with `draw` writing text in `font` (see
    /// [`OverlayCanvas::with_font`]); `None` is the built-in 8 x 8 font.
    pub fn update_with_font(
        &mut self,
        width: u32,
        height: u32,
        regions: &[HudBounds],
        font: Option<&wolf_render::FontFace>,
        draw: impl FnOnce(&mut OverlayCanvas<'_>),
    ) {
        self.update_inner(
            width,
            height,
            regions,
            |pixels| draw(&mut OverlayCanvas::from_slice(width, height, pixels).with_font(font)),
            true,
        );
    }

    /// Like [`Self::update`], with `draw` given the layer's pixels themselves (row-major,
    /// `width * height`) instead of a canvas: for a renderer that has its own idea of drawing, like
    /// the settings modal's. It must stay inside `regions`, and it writes **premultiplied** pixels
    /// (see the [module](self)), which are kept exactly as given.
    pub fn update_slice(
        &mut self,
        width: u32,
        height: u32,
        regions: &[HudBounds],
        draw: impl FnOnce(&mut [Color]),
    ) {
        self.update_inner(width, height, regions, draw, false);
    }

    /// Like [`Self::update_slice`], for a frame that changed only inside `region` while the rest
    /// of the layer stays as the last update left it (a settled drawer over its dimmed backdrop):
    /// only `region` is cleared, redrawn and reported by [`Self::dirty`], and [`Self::drawn`] is
    /// kept. `draw` must stay inside `region`. A layer that is not yet this size, or whose
    /// overlay does not hold `region`, is updated as `update_slice` would with `region` alone.
    pub fn update_slice_within(
        &mut self,
        width: u32,
        height: u32,
        region: HudBounds,
        draw: impl FnOnce(&mut [Color]),
    ) {
        self.update_regions_within(width, height, &[region], draw);
    }

    /// Like [`Self::update_slice_within`], for several rectangles at once (the figures of the
    /// performance display). With none, nothing changes and nothing is reported.
    pub fn update_regions_within(
        &mut self,
        width: u32,
        height: u32,
        regions: &[HudBounds],
        draw: impl FnOnce(&mut [Color]),
    ) {
        if regions.is_empty() {
            return;
        }
        let sized = (width, height) == (self.width, self.height)
            && self.pixels.len() == (width as usize).saturating_mul(height as usize);
        let mut rects = Vec::with_capacity(regions.len());
        for region in regions {
            let Some(rect) = LayerRect::clip(*region, width, height)
                .filter(|rect| sized && self.drawn.iter().any(|drawn| drawn.contains(*rect)))
            else {
                self.update_slice(width, height, regions, draw);
                return;
            };
            push_uncovered(&mut rects, rect);
        }
        for rect in &rects {
            self.clear(*rect);
        }
        draw(&mut self.pixels);
        self.dirty = rects;
        self.stamp();
    }

    /// The slide the layer is to be drawn with; `None` draws it as it is.
    #[must_use]
    pub const fn slide(&self) -> Option<LayerSlide> {
        self.slide
    }

    /// Sets how the layer is drawn until its next update. The pixels and the revision stay.
    pub const fn set_slide(&mut self, slide: Option<LayerSlide>) {
        self.slide = slide;
    }

    /// Records that the pixels or the size changed, by what [`Self::dirty`] lists.
    fn stamp(&mut self) {
        self.slide = None;
        self.previous_revision = self.revision;
        self.revision = next_revision();
    }

    /// The update both of the above are. `draw_is_straight`: `draw` writes straight-alpha colors,
    /// which are converted in the rectangles it was allowed to draw in.
    fn update_inner(
        &mut self,
        width: u32,
        height: u32,
        regions: &[HudBounds],
        draw: impl FnOnce(&mut [Color]),
        draw_is_straight: bool,
    ) {
        let count = (width as usize).saturating_mul(height as usize);
        if count == 0 || count > MAX_PIXELS {
            if !self.pixels.is_empty() {
                *self = Self {
                    revision: self.revision,
                    ..Self::default()
                };
                self.stamp();
            }
            return;
        }
        let mut dirty: Vec<LayerRect> = Vec::new();
        if (width, height) != (self.width, self.height) || self.pixels.len() != count {
            self.pixels = vec![Color::TRANSPARENT; count];
            (self.width, self.height) = (width, height);
            dirty.extend(LayerRect::full(width, height));
        } else {
            for rect in std::mem::take(&mut self.drawn) {
                push_uncovered(&mut dirty, rect);
            }
        }
        let drawn: Vec<LayerRect> = regions
            .iter()
            .filter_map(|bounds| LayerRect::clip(*bounds, width, height))
            .collect();
        for rect in &drawn {
            push_uncovered(&mut dirty, *rect);
        }
        for rect in &dirty {
            self.clear(*rect);
        }
        draw(&mut self.pixels);
        if draw_is_straight {
            for rect in &drawn {
                self.premultiply(*rect);
            }
        }
        self.drawn = drawn;
        self.dirty = dirty;
        if self.dirty.is_empty() {
            // Nothing was or is drawn, so no pixel changed: the revision stands, and there is no
            // change from an earlier one to list.
            self.previous_revision = self.revision;
        } else {
            self.stamp();
        }
    }

    /// The bytes (RGBA, row after row) of the pixels of `rect`, for a texture upload. A rectangle
    /// as wide as the layer is a run of the layer's own pixels and is borrowed from it; any other
    /// is packed into `scratch` row by row.
    pub fn rect_bytes<'a>(&'a self, rect: LayerRect, scratch: &'a mut Vec<u8>) -> &'a [u8] {
        let width = self.width as usize;
        if rect.x == 0 && rect.width == self.width {
            let start = rect.y as usize * width;
            let end = start + rect.height as usize * width;
            if let Some(run) = self.pixels.get(start..end) {
                return bytemuck::cast_slice(run);
            }
        }
        scratch.clear();
        scratch.reserve(rect.width as usize * rect.height as usize * 4);
        for row in self.rows(rect) {
            scratch.extend_from_slice(bytemuck::cast_slice(row));
        }
        scratch
    }

    /// Multiplies the color channels of the pixels of `rect` by their alpha.
    fn premultiply(&mut self, rect: LayerRect) {
        let width = self.width as usize;
        for row in rect.y..rect.y + rect.height {
            let start = row as usize * width + rect.x as usize;
            if let Some(span) = self.pixels.get_mut(start..start + rect.width as usize) {
                for pixel in span {
                    *pixel = pixel.premultiplied();
                }
            }
        }
    }

    fn clear(&mut self, rect: LayerRect) {
        let width = self.width as usize;
        for row in rect.y..rect.y + rect.height {
            let start = row as usize * width + rect.x as usize;
            if let Some(span) = self.pixels.get_mut(start..start + rect.width as usize) {
                span.fill(Color::TRANSPARENT);
            }
        }
    }

    /// The layer's size in window pixels, `(0, 0)` before the first update.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Row-major, `width * height` premultiplied pixels; transparent wherever nothing is drawn.
    pub fn pixels(&self) -> &[Color] {
        &self.pixels
    }

    /// The rectangles the overlay is in now.
    pub fn drawn(&self) -> &[LayerRect] {
        &self.drawn
    }

    /// The rectangles the last update changed.
    pub fn dirty(&self) -> &[LayerRect] {
        &self.dirty
    }

    /// A stamp of the layer's pixels and size: it changes with each update that draws or clears
    /// something and with a change of size, never repeats (not even across layers), and only
    /// grows. `0` before the first change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// What a copy made at revision `uploaded` (`None`: there is none) needs to match the layer.
    pub fn upload_since(&self, uploaded: Option<u64>) -> LayerUpload<'_> {
        match uploaded {
            Some(uploaded) if uploaded == self.revision => LayerUpload::Current,
            Some(uploaded) if uploaded == self.previous_revision => {
                LayerUpload::Changed(&self.dirty)
            }
            _ => LayerUpload::Whole,
        }
    }

    /// The pixels of `rect`, row by row.
    pub fn rows(&self, rect: LayerRect) -> impl Iterator<Item = &[Color]> {
        let width = self.width as usize;
        (rect.y..rect.y + rect.height).filter_map(move |row| {
            let start = row as usize * width + rect.x as usize;
            self.pixels.get(start..start + rect.width as usize)
        })
    }
}

/// Blends `layer`'s drawn rectangles onto `target`, a `width` x `height` buffer of `u32` pixels
/// written by `encode`. A pixel of the overlay with no alpha is left alone. The layer is
/// premultiplied, so a pixel is added to the target dimmed by its alpha, with no division. The
/// target is opaque, so the result is too.
pub fn composite_onto<T: Copy>(
    layer: &OverlayLayer,
    target: &mut [T],
    width: u32,
    height: u32,
    decode: impl Fn(T) -> Color,
    encode: impl Fn(Color) -> T,
) {
    if layer.size() != (width, height) {
        return;
    }
    if let Some(slide) = layer.slide() {
        composite_slide(layer, slide, target, width, decode, encode);
        return;
    }
    for rect in layer.drawn() {
        for (row, source) in (rect.y..rect.y + rect.height).zip(layer.rows(*rect)) {
            let start = row as usize * width as usize + rect.x as usize;
            let Some(span) = target.get_mut(start..start + rect.width as usize) else {
                continue;
            };
            for (pixel, over) in span.iter_mut().zip(source) {
                match over.a {
                    0 => {}
                    255 => *pixel = encode(*over),
                    _ => *pixel = encode(over.blend_premultiplied_over(decode(*pixel))),
                }
            }
        }
    }
}

/// [`composite_onto`] for a layer on a slide (see [`LayerSlide`]).
fn composite_slide<T: Copy>(
    layer: &OverlayLayer,
    slide: LayerSlide,
    target: &mut [T],
    width: u32,
    decode: impl Fn(T) -> Color,
    encode: impl Fn(Color) -> T,
) {
    let width = width as usize;
    if width == 0 {
        return;
    }
    // What the black over the screen leaves of each channel of the opaque picture under it,
    // rounded as the blend rounds.
    let through = 255 - u32::from(slide.dim);
    let table: [u8; 256] = std::array::from_fn(|v| {
        let v = u32::try_from(v).unwrap_or(0);
        u8::try_from((v * through + 127) / 255).unwrap_or(u8::MAX)
    });
    let dimmed = |c: Color| {
        Color::rgb(
            table[usize::from(c.r)],
            table[usize::from(c.g)],
            table[usize::from(c.b)],
        )
    };
    let from = (slide.left as usize).saturating_add(slide.offset as usize);
    let edge = from.min(width);
    for (row, source) in target
        .chunks_exact_mut(width)
        .zip(layer.pixels().chunks_exact(width))
    {
        let (beside, under) = row.split_at_mut(edge);
        if slide.dim > 0 {
            for pixel in beside {
                *pixel = encode(dimmed(decode(*pixel)));
            }
        }
        let card = source.get(slide.left as usize..).unwrap_or_default();
        for (pixel, over) in under.iter_mut().zip(card) {
            *pixel = encode(match over.a {
                255 => *over,
                0 => dimmed(decode(*pixel)),
                _ => over.blend_premultiplied_over(dimmed(decode(*pixel))),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const INK: Color = Color::rgb(200, 100, 50);

    fn bounds(x: i32, y: i32, width: u32, height: u32) -> HudBounds {
        HudBounds {
            x,
            y,
            width,
            height,
        }
    }

    fn at(layer: &OverlayLayer, x: u32, y: u32) -> Color {
        layer.pixels()[(y * layer.size().0 + x) as usize]
    }

    #[allow(clippy::cast_possible_truncation)]
    fn inked(layer: &OverlayLayer) -> Vec<(u32, u32)> {
        let width = layer.size().0;
        layer
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, pixel)| **pixel != Color::TRANSPARENT)
            .map(|(index, _)| (index as u32 % width, index as u32 / width))
            .collect()
    }

    #[test]
    fn update_with_a_face_hands_it_to_the_canvas() {
        let face =
            wolf_render::FontFace::from_vec(wolf_render::test_font::synthetic_font("Face"), 0)
                .unwrap();
        let region = bounds(0, 0, 32, 16);
        let mut layer = OverlayLayer::new();
        layer.update_with_font(32, 16, &[region], Some(&face), |canvas| {
            assert!(canvas.font.is_some());
            canvas.draw_text("m", 0, 0, 1, INK);
        });
        let smooth = layer.pixels().to_vec();
        layer.update(32, 16, &[region], |canvas| {
            assert!(canvas.font.is_none());
            canvas.draw_text("m", 0, 0, 1, INK);
        });
        assert_ne!(layer.pixels(), smooth);
    }

    /// Paints the `columns` of every row of a `width`-wide layer.
    fn fill_columns(pixels: &mut [Color], width: usize, columns: std::ops::Range<usize>, c: Color) {
        for row in pixels.chunks_mut(width) {
            row[columns.clone()].fill(c);
        }
    }

    #[test]
    fn an_update_within_a_region_redraws_and_reports_only_that_region() {
        let mut layer = OverlayLayer::new();
        let paint = |pixels: &mut [Color]| pixels.fill(INK.premultiplied());
        layer.update_slice(8, 4, &[bounds(0, 0, 8, 4)], paint);
        // Only the right half changes; the left keeps what the full update gave it.
        layer.update_slice_within(8, 4, bounds(4, 0, 4, 4), |pixels| {
            fill_columns(pixels, 8, 4..8, Color::rgba(1, 2, 3, 255));
        });
        assert_eq!(
            layer.dirty(),
            [LayerRect {
                x: 4,
                y: 0,
                width: 4,
                height: 4
            }]
        );
        assert_eq!(layer.drawn().len(), 1);
        assert_eq!(
            layer.drawn()[0].width,
            8,
            "the overlay still spans the layer"
        );
        assert_eq!(at(&layer, 0, 0), INK.premultiplied());
        assert_eq!(at(&layer, 3, 3), INK.premultiplied());
        assert_eq!(at(&layer, 4, 0), Color::rgba(1, 2, 3, 255));
        assert_eq!(at(&layer, 7, 3), Color::rgba(1, 2, 3, 255));
        // The next full-screen update still clears the whole layer first.
        layer.update_slice(8, 4, &[bounds(0, 0, 8, 4)], |_| {});
        assert_eq!(at(&layer, 0, 0), Color::TRANSPARENT);
        assert_eq!(at(&layer, 7, 3), Color::TRANSPARENT);
    }

    #[test]
    fn an_update_within_a_region_the_overlay_does_not_hold_starts_from_that_region() {
        let mut layer = OverlayLayer::new();
        layer.update_slice_within(8, 4, bounds(4, 0, 4, 4), |pixels| {
            fill_columns(pixels, 8, 4..8, INK.premultiplied());
        });
        assert_eq!(layer.size(), (8, 4));
        assert_eq!(layer.drawn().len(), 1);
        assert_eq!(layer.drawn()[0].x, 4);
        assert_eq!(at(&layer, 0, 0), Color::TRANSPARENT);
        assert_eq!(at(&layer, 5, 1), INK.premultiplied());
    }

    #[test]
    fn the_first_update_is_dirty_everywhere_and_draws_only_the_regions() {
        let mut layer = OverlayLayer::new();
        let region = bounds(2, 3, 4, 2);
        layer.update(16, 8, &[region], |canvas| {
            canvas.fill_rect(2, 3, 4, 2, INK);
        });
        assert_eq!(layer.size(), (16, 8));
        assert_eq!(layer.dirty()[0], LayerRect::full(16, 8).unwrap());
        assert_eq!(
            layer.drawn(),
            [LayerRect {
                x: 2,
                y: 3,
                width: 4,
                height: 2
            }]
        );
        assert_eq!(inked(&layer).len(), 8);
        assert_eq!(at(&layer, 2, 3), INK);
        assert_eq!(at(&layer, 6, 3), Color::TRANSPARENT);
    }

    #[test]
    fn consecutive_full_screen_updates_report_one_rectangle() {
        let mut layer = OverlayLayer::new();
        let full = [bounds(0, 0, 16, 8)];
        // The first update is the whole layer already, and so is the region.
        layer.update(16, 8, &full, |c| c.fill_rect(0, 0, 16, 8, INK));
        assert_eq!(layer.dirty(), [LayerRect::full(16, 8).unwrap()]);
        // The next one: where the overlay was and where it is are the same screen.
        layer.update(16, 8, &full, |c| c.fill_rect(0, 0, 16, 8, INK));
        assert_eq!(layer.dirty(), [LayerRect::full(16, 8).unwrap()]);
        assert_eq!(layer.drawn(), [LayerRect::full(16, 8).unwrap()]);
        // A region overshooting the window clips to the same rectangle.
        layer.update(16, 8, &[bounds(-4, -4, 99, 99)], |_| {});
        assert_eq!(layer.dirty(), [LayerRect::full(16, 8).unwrap()]);
    }

    #[test]
    fn a_region_inside_another_adds_no_rectangle() {
        let mut layer = OverlayLayer::new();
        let regions = [bounds(0, 0, 8, 8), bounds(2, 2, 3, 3), bounds(12, 0, 2, 2)];
        layer.update(16, 8, &regions, |_| {});
        layer.update(16, 8, &regions, |_| {});
        let dirty = layer.dirty();
        assert_eq!(dirty.len(), 2);
        assert!(dirty.iter().any(|r| (r.x, r.width) == (0, 8)));
        assert!(dirty.iter().any(|r| (r.x, r.width) == (12, 2)));
        // A larger region replaces the smaller one it holds.
        layer.update(16, 8, &[bounds(0, 0, 16, 8)], |_| {});
        assert_eq!(layer.dirty(), [LayerRect::full(16, 8).unwrap()]);
    }

    #[test]
    fn rect_bytes_are_rgba_rows_borrowed_when_full_width() {
        let mut layer = OverlayLayer::new();
        layer.update(4, 3, &[bounds(0, 0, 4, 3)], |c| {
            c.fill_rect(1, 1, 1, 1, Color::rgba(1, 2, 3, 255));
        });
        let mut scratch = Vec::new();
        let full = LayerRect::full(4, 3).unwrap();
        let bytes = layer.rect_bytes(full, &mut scratch).to_vec();
        assert_eq!(bytes.len(), 4 * 3 * 4);
        assert_eq!(bytes[(4 + 1) * 4..(4 + 1) * 4 + 4], [1, 2, 3, 255]);
        assert!(scratch.is_empty(), "a full-width run is not copied");
        // A narrower rectangle packs its rows.
        let part = LayerRect {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        };
        let bytes = layer.rect_bytes(part, &mut scratch).to_vec();
        assert_eq!(bytes.len(), 2 * 2 * 4);
        assert_eq!(bytes[..4], [1, 2, 3, 255]);
        assert_eq!(bytes[4..], [0; 12]);
        // Full-width rows from the middle of the layer.
        let rows = LayerRect {
            x: 0,
            y: 1,
            width: 4,
            height: 1,
        };
        assert_eq!(layer.rect_bytes(rows, &mut scratch).len(), 16);
    }

    #[test]
    fn a_moved_region_clears_its_old_place_and_reports_both() {
        let mut layer = OverlayLayer::new();
        layer.update(16, 8, &[bounds(0, 0, 3, 3)], |c| {
            c.fill_rect(0, 0, 3, 3, INK)
        });
        layer.update(16, 8, &[bounds(10, 4, 3, 3)], |c| {
            c.fill_rect(10, 4, 3, 3, INK);
        });
        assert!(inked(&layer).iter().all(|&(x, y)| x >= 10 && y >= 4));
        assert_eq!(inked(&layer).len(), 9);
        let dirty = layer.dirty();
        assert_eq!(dirty.len(), 2);
        assert!(dirty.iter().any(|r| (r.x, r.y) == (0, 0)));
        assert!(dirty.iter().any(|r| (r.x, r.y) == (10, 4)));
        assert_eq!(layer.drawn().len(), 1);
    }

    #[test]
    fn no_regions_clears_what_was_drawn() {
        let mut layer = OverlayLayer::new();
        layer.update(8, 8, &[bounds(1, 1, 2, 2)], |c| {
            c.fill_rect(1, 1, 2, 2, INK)
        });
        layer.update(8, 8, &[], |_| {});
        assert!(inked(&layer).is_empty());
        assert!(layer.drawn().is_empty());
        assert_eq!(layer.dirty().len(), 1, "the old place");
    }

    #[test]
    fn a_new_size_starts_over() {
        let mut layer = OverlayLayer::new();
        layer.update(8, 8, &[bounds(0, 0, 8, 8)], |c| {
            c.fill_rect(0, 0, 8, 8, INK)
        });
        layer.update(10, 6, &[], |_| {});
        assert_eq!(layer.size(), (10, 6));
        assert_eq!(layer.pixels().len(), 60);
        assert!(inked(&layer).is_empty());
        assert_eq!(layer.dirty(), [LayerRect::full(10, 6).unwrap()]);
    }

    #[test]
    fn the_revision_moves_only_when_the_pixels_or_the_size_change() {
        let mut layer = OverlayLayer::new();
        assert_eq!(layer.revision(), 0);
        let region = bounds(1, 1, 2, 2);
        layer.update(8, 8, &[region], |c| c.fill_rect(1, 1, 2, 2, INK));
        let first = layer.revision();
        assert!(first > 0);
        // Reading changes nothing, however often a presenter asks.
        let _ = (layer.dirty(), layer.drawn(), layer.pixels());
        assert_eq!(layer.revision(), first);
        layer.update_slice(8, 8, &[region], |_| {});
        let second = layer.revision();
        assert!(second > first);
        layer.update_slice_within(8, 8, region, |_| {});
        let third = layer.revision();
        assert!(third > second, "within a region");
        layer.update(8, 8, &[], |_| {});
        let cleared = layer.revision();
        assert!(cleared > third, "the clear is a change");
        // Nothing drawn, nothing to clear: the same pixels.
        layer.update(8, 8, &[], |_| {});
        assert_eq!(layer.revision(), cleared);
        layer.update(10, 6, &[], |_| {});
        let resized = layer.revision();
        assert!(resized > cleared, "a new size");
        layer.update(0, 5, &[], |_| {});
        let gone = layer.revision();
        assert!(gone > resized, "no layer at all");
        layer.update(0, 5, &[], |_| {});
        assert_eq!(layer.revision(), gone, "still none");
    }

    #[test]
    fn a_layer_made_anew_repeats_no_revision() {
        let draw = || {
            let mut layer = OverlayLayer::new();
            layer.update(8, 8, &[bounds(0, 0, 8, 8)], |_| {});
            layer.revision()
        };
        let old = draw();
        assert!(draw() > old);
    }

    #[test]
    fn a_copy_uploads_nothing_the_changes_or_everything() {
        let mut layer = OverlayLayer::new();
        layer.update(8, 8, &[bounds(0, 0, 2, 2)], |_| {});
        assert_eq!(layer.upload_since(None), LayerUpload::Whole);
        let first = layer.revision();
        // The dirty rectangles stay listed; the copy that has them takes nothing.
        assert!(!layer.dirty().is_empty());
        assert_eq!(layer.upload_since(Some(first)), LayerUpload::Current);
        layer.update(8, 8, &[bounds(4, 4, 2, 2)], |_| {});
        assert_eq!(
            layer.upload_since(Some(first)),
            LayerUpload::Changed(layer.dirty())
        );
        // Two changes behind, the dirty rectangles no longer cover all it missed.
        layer.update(8, 8, &[bounds(6, 6, 2, 2)], |_| {});
        assert_eq!(layer.upload_since(Some(first)), LayerUpload::Whole);
        // An update that changed nothing lists no change from any earlier revision.
        layer.update(8, 8, &[], |_| {});
        let cleared = layer.revision();
        layer.update(8, 8, &[], |_| {});
        assert_eq!(layer.upload_since(Some(cleared)), LayerUpload::Current);
        assert_eq!(layer.upload_since(Some(first)), LayerUpload::Whole);
    }

    #[test]
    fn regions_are_clipped_to_the_layer() {
        let mut layer = OverlayLayer::new();
        layer.update(
            8,
            8,
            &[
                bounds(-4, -4, 8, 8),
                bounds(6, 6, 10, 10),
                bounds(20, 20, 3, 3),
            ],
            |_| {},
        );
        assert_eq!(
            layer.drawn(),
            [
                LayerRect {
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 4
                },
                LayerRect {
                    x: 6,
                    y: 6,
                    width: 2,
                    height: 2
                }
            ]
        );
    }

    #[test]
    fn an_empty_or_huge_window_has_no_layer() {
        let mut layer = OverlayLayer::new();
        layer.update(8, 8, &[], |_| {});
        layer.update(0, 5, &[], |_| panic!("nothing to draw on"));
        assert_eq!(layer.size(), (0, 0));
        assert!(layer.pixels().is_empty());
        layer.update(u32::MAX, u32::MAX, &[], |_| panic!("too big"));
        assert!(layer.pixels().is_empty());
        assert!(layer.dirty().is_empty());
    }

    #[allow(clippy::cast_possible_truncation)]
    fn opaque(pixel: u32) -> Color {
        Color::rgb((pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8)
    }

    fn pack(color: Color) -> u32 {
        color.to_u32_argb() & 0x00FF_FFFF
    }

    #[test]
    fn compositing_blends_only_the_drawn_pixels() {
        let mut layer = OverlayLayer::new();
        let half = Color::rgba(255, 255, 255, 128);
        layer.update(4, 2, &[bounds(1, 0, 2, 1)], |c| {
            c.fill_rect(1, 0, 1, 1, half);
            c.fill_rect(2, 0, 1, 1, INK);
        });
        let back = pack(Color::rgb(0, 0, 0));
        let mut target = vec![back; 8];
        composite_onto(&layer, &mut target, 4, 2, opaque, pack);
        assert_eq!(opaque(target[0]), Color::rgb(0, 0, 0));
        assert_eq!(opaque(target[1]), half.blend_over(Color::rgb(0, 0, 0)));
        assert_eq!(opaque(target[2]), INK, "an opaque pixel replaces");
        assert_eq!(target[3], back);
        assert!(
            target[4..].iter().all(|&p| p == back),
            "other rows untouched"
        );
    }

    #[test]
    fn what_a_canvas_draws_is_stored_premultiplied() {
        let mut layer = OverlayLayer::new();
        layer.update(4, 2, &[bounds(0, 0, 4, 2)], |canvas| {
            canvas.fill_rect(0, 0, 1, 1, Color::rgba(200, 100, 50, 128));
            canvas.fill_rect(1, 0, 1, 1, INK);
        });
        assert_eq!(at(&layer, 0, 0), Color::rgba(100, 50, 25, 128));
        assert_eq!(at(&layer, 1, 0), INK, "opaque is the same either way");
        assert_eq!(at(&layer, 2, 0), Color::TRANSPARENT);
        assert!(
            layer
                .pixels()
                .iter()
                .all(|p| p.r <= p.a && p.g <= p.a && p.b <= p.a),
            "no channel is above its alpha"
        );
    }

    #[test]
    fn a_renderer_that_draws_premultiplied_pixels_is_stored_as_it_gave_them() {
        let mut layer = OverlayLayer::new();
        let given = Color::rgba(50, 100, 0, 128);
        layer.update_slice(4, 2, &[bounds(0, 0, 4, 2)], |pixels| pixels[3] = given);
        assert_eq!(at(&layer, 3, 0), given, "no division, no second multiply");
    }

    #[test]
    fn compositing_a_premultiplied_pixel_dims_the_background_by_its_alpha() {
        let mut layer = OverlayLayer::new();
        layer.update_slice(2, 1, &[bounds(0, 0, 2, 1)], |pixels| {
            pixels[0] = Color::rgba(50, 100, 0, 128);
        });
        let mut target = vec![pack(Color::rgb(200, 200, 200)); 2];
        composite_onto(&layer, &mut target, 2, 1, opaque, pack);
        // 50 + 200 * 127 / 255, 100 + 200 * 127 / 255, 0 + 200 * 127 / 255.
        assert_eq!(opaque(target[0]), Color::rgb(150, 200, 100));
        assert_eq!(target[1], pack(Color::rgb(200, 200, 200)));
    }

    #[test]
    fn compositing_onto_a_buffer_of_another_size_does_nothing() {
        let mut layer = OverlayLayer::new();
        layer.update(4, 2, &[bounds(0, 0, 4, 2)], |c| {
            c.fill_rect(0, 0, 4, 2, INK)
        });
        let mut target = vec![0_u32; 6];
        composite_onto(&layer, &mut target, 3, 2, opaque, pack);
        assert!(target.iter().all(|&p| p == 0));
        // A buffer too short for the layer is skipped row by row, not indexed past its end.
        let mut short = vec![0_u32; 5];
        composite_onto(&layer, &mut short, 4, 2, opaque, pack);
    }

    #[test]
    fn a_sliding_layer_is_drawn_moved_over_a_dimmed_screen() {
        let mut layer = OverlayLayer::new();
        // Columns 2 and 3 are the card; column 1 is backdrop, which a slide leaves behind.
        layer.update_slice(4, 1, &[bounds(0, 0, 4, 1)], |pixels| {
            pixels[1] = Color::rgba(0, 0, 0, 136);
            pixels[2] = INK;
            pixels[3] = INK;
        });
        layer.set_slide(Some(LayerSlide {
            left: 2,
            offset: 1,
            dim: 51,
        }));
        let white = Color::rgb(255, 255, 255);
        let mut screen = [white; 4];
        composite_onto(&layer, &mut screen, 4, 1, |c| c, |c| c);
        let dimmed = Color::rgba(0, 0, 0, 51).blend_premultiplied_over(white);
        assert_eq!(screen, [dimmed, dimmed, dimmed, INK]);
        // The next update is drawn as it is again.
        layer.update_slice_within(4, 1, bounds(0, 0, 1, 1), |_| {});
        assert_eq!(layer.slide(), None);
    }
}
