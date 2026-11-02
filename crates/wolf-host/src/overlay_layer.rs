// crates/wolf-host/src/overlay_layer.rs
//! A window-sized transparent pixel layer the overlay is drawn into, and the rectangles of it
//! that changed.
//!
//! The overlay (the HUD badge, the gear, the settings modal) is small most of the time, so a
//! presenter should not touch every window pixel for it: [`OverlayLayer::update`] clears and
//! redraws only the rectangles the overlay occupies now or occupied on the previous update, and
//! reports them. A GPU presenter uploads [`OverlayLayer::dirty`] and draws the layer over the
//! game; a CPU presenter blends [`OverlayLayer::drawn`] onto its buffer.

use wolf_render::Color;
use wolf_render::overlay::{HudBounds, OverlayCanvas};

/// A rectangle of the layer in window pixels, always inside it and never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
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

/// The most pixels a layer holds (a 16K screen); a larger window gets no overlay rather than an
/// allocation that could fail.
const MAX_PIXELS: usize = 8192 * 8192;

/// See the [module](self).
#[derive(Debug, Default)]
pub struct OverlayLayer {
    width: u32,
    height: u32,
    pixels: Vec<Color>,
    /// Where the overlay is now.
    drawn: Vec<LayerRect>,
    /// What changed on the last update: where the overlay is now and where it was.
    dirty: Vec<LayerRect>,
}

impl OverlayLayer {
    pub fn new() -> Self {
        Self::default()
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
        font: Option<&fontdue::Font>,
        draw: impl FnOnce(&mut OverlayCanvas<'_>),
    ) {
        self.update_slice(width, height, regions, |pixels| {
            draw(&mut OverlayCanvas::from_slice(width, height, pixels).with_font(font));
        });
    }

    /// Like [`Self::update`], with `draw` given the layer's pixels themselves (row-major,
    /// `width * height`) instead of a canvas: for a renderer that has its own idea of drawing, like
    /// the settings modal's. It must stay inside `regions`.
    pub fn update_slice(
        &mut self,
        width: u32,
        height: u32,
        regions: &[HudBounds],
        draw: impl FnOnce(&mut [Color]),
    ) {
        let count = (width as usize).saturating_mul(height as usize);
        if count == 0 || count > MAX_PIXELS {
            *self = Self::default();
            return;
        }
        let mut dirty: Vec<LayerRect> = Vec::new();
        if (width, height) != (self.width, self.height) || self.pixels.len() != count {
            self.pixels = vec![Color::TRANSPARENT; count];
            (self.width, self.height) = (width, height);
            dirty.extend(LayerRect::full(width, height));
        } else {
            dirty.append(&mut self.drawn);
        }
        let drawn: Vec<LayerRect> = regions
            .iter()
            .filter_map(|bounds| LayerRect::clip(*bounds, width, height))
            .collect();
        dirty.extend(drawn.iter().copied());
        for rect in &dirty {
            self.clear(*rect);
        }
        draw(&mut self.pixels);
        self.drawn = drawn;
        self.dirty = dirty;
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

    /// Row-major, `width * height` pixels; transparent wherever nothing is drawn.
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
/// written by `encode`. A pixel of the overlay with no alpha is left alone. The target is opaque,
/// so the result is too.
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
                    _ => *pixel = encode(over.blend_over(decode(*pixel))),
                }
            }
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
        let face = fontdue::Font::from_bytes(
            wolf_render::test_font::synthetic_font("Face"),
            fontdue::FontSettings::default(),
        )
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
}
