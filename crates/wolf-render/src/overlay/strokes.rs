//! Thin outlines: line segments of any width with round, anti-aliased ends.

use super::OverlayCanvas;
use crate::Color;

/// A segment from one point to another, in canvas pixels.
pub type Segment = ((f32, f32), (f32, f32));

impl OverlayCanvas<'_> {
    /// Strokes `segments` as one shape, `width` pixels wide: each pixel is painted once, so
    /// strokes that join or cross do not blend twice.
    pub fn stroke_segments(&mut self, segments: &[Segment], width: f32, color: Color) {
        let reach = width / 2.0 + 1.0;
        let points = || segments.iter().flat_map(|&(from, to)| [from, to]);
        let low = |pick: fn((f32, f32)) -> f32| points().map(pick).fold(f32::INFINITY, f32::min);
        let high =
            |pick: fn((f32, f32)) -> f32| points().map(pick).fold(f32::NEG_INFINITY, f32::max);
        if segments.is_empty() || color.a == 0 {
            return;
        }
        // The cast saturates, and pixels outside the canvas are clipped.
        #[allow(clippy::cast_possible_truncation)]
        let px = |v: f32| v.round() as i32;
        let (x0, x1) = (px(low(|p| p.0) - reach), px(high(|p| p.0) + reach));
        let (y0, y1) = (px(low(|p| p.1) - reach), px(high(|p| p.1) + reach));
        for y in y0.max(0)..=y1.min(i32::try_from(self.height).unwrap_or(i32::MAX)) {
            for x in x0.max(0)..=x1.min(i32::try_from(self.width).unwrap_or(i32::MAX)) {
                #[allow(clippy::cast_precision_loss)]
                let at = (x as f32 + 0.5, y as f32 + 0.5);
                let distance = segments
                    .iter()
                    .map(|&segment| distance(at, segment))
                    .fold(f32::INFINITY, f32::min);
                let coverage = (width / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let alpha = (f32::from(color.a) * coverage).round() as u8;
                if alpha > 0 {
                    self.blend_pixel(x, y, Color { a: alpha, ..color });
                }
            }
        }
    }
}

/// How far `point` is from the segment.
fn distance(point: (f32, f32), (from, to): Segment) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx * dx + dy * dy;
    let (sx, sy) = (point.0 - from.0, point.1 - from.1);
    let along = if length > f32::EPSILON {
        ((sx * dx + sy * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (sx - along * dx).hypot(sy - along * dy)
}
