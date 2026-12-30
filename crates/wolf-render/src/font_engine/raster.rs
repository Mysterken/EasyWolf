//! A rasterized glyph and the ways it is grown: borders, thickness and synthetic bold.

use super::MAX_BORDER_WIDTH;
use crate::font_face::GlyphBitmap;

/// A glyph rasterized: its offset from the pen, size and 8-bit coverage,
/// `width` x `height`, top row first.
pub(super) struct Raster {
    pub(super) xmin: i32,
    pub(super) ymin: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) coverage: Vec<u8>,
}

impl Raster {
    pub(super) fn new(glyph: GlyphBitmap) -> Self {
        Self {
            xmin: glyph.xmin,
            ymin: glyph.ymin,
            width: glyph.width,
            height: glyph.height,
            coverage: glyph.coverage,
        }
    }

    /// The glyph grown by `radius` pixels all around: each pixel takes the
    /// strongest coverage within `radius` of it (a disc). This is the outline
    /// `\E` draws under 1-bit text, and under smoothed text at the widths
    /// [`blended_rows`] has no offsets for.
    pub(super) fn dilated(&self, radius: u8) -> Self {
        let radius = radius.min(MAX_BORDER_WIDTH);
        let r = i32::from(radius);
        let grow = usize::from(radius);
        let (width, height) = (self.width + 2 * grow, self.height + 2 * grow);
        let mut coverage = vec![0u8; width * height];
        // The disc's rows, top to bottom: row `dy` (of `0..=2 * grow`, the disc's middle at
        // `grow`) spans `half` cells either side of the middle column.
        let halves = &DISC_HALF_WIDTHS[grow];
        for (index, &ink) in self.coverage.iter().enumerate() {
            if ink == 0 {
                continue;
            }
            let (col, row) = (index % self.width, index / self.width);
            for dy in 0..=2 * grow {
                let half = usize::from(halves[dy.abs_diff(grow)]);
                // The disc is within `radius`, so its cells are inside the grown bitmap.
                let start = (row + dy) * width + col + grow - half;
                for slot in &mut coverage[start..=start + 2 * half] {
                    *slot = (*slot).max(ink);
                }
            }
        }
        Self {
            xmin: self.xmin - r,
            ymin: self.ymin - r,
            width,
            height,
            coverage,
        }
    }

    /// The outline `\E` draws under smoothed text, `radius` pixels wide: the glyph blended once
    /// at every offset of `rows` (see [`blended_rows`]), so a pixel's coverage is
    /// `1 - prod(1 - f)` over the glyph coverages `f` that reach it.
    pub(super) fn blended(&self, radius: u8, rows: &[usize]) -> Self {
        let grow = usize::from(radius);
        let (width, height) = (self.width + 2 * grow, self.height + 2 * grow);
        // How much of what lies under each pixel still shows through, `u16::MAX` for all of it.
        let mut clear = vec![u16::MAX; width * height];
        for (index, &ink) in self.coverage.iter().enumerate() {
            if ink == 0 {
                continue;
            }
            let through = u32::from(u8::MAX - ink);
            let (col, row) = (index % self.width, index / self.width);
            for dy in 0..=2 * grow {
                let half = rows[dy.abs_diff(grow)];
                // No offset is further than `radius`, so its cells are inside the grown bitmap.
                let start = (row + dy) * width + col + grow - half;
                for slot in &mut clear[start..=start + 2 * half] {
                    let left = (u32::from(*slot) * through + 127) / 255;
                    *slot = u16::try_from(left).unwrap_or(u16::MAX);
                }
            }
        }
        let coverage = clear
            .into_iter()
            .map(|left| {
                let shows = (u32::from(left) * 255 + 32_767) / 65_535;
                u8::MAX - u8::try_from(shows).unwrap_or(u8::MAX)
            })
            .collect();
        Self {
            xmin: self.xmin - i32::from(radius),
            ymin: self.ymin - i32::from(radius),
            width,
            height,
            coverage,
        }
    }

    /// The glyph with its ink smeared `right` pixels rightward and `up` pixels upward, then
    /// averaged over squares of `n` pixels: GDI's synthetic bold of a `TrueType` glyph rasterized
    /// `n` times larger than it is drawn. The squares are aligned on the pen and the baseline, so
    /// the left and bottom edges stay where they were.
    pub(super) fn smeared_down(&self, right: usize, up: usize, n: i32) -> Self {
        let (wide, tall) = (self.width + right, self.height + up);
        let mut across = vec![0u8; wide * self.height];
        for (index, &ink) in self.coverage.iter().enumerate() {
            let start = index / self.width * wide + index % self.width;
            for slot in &mut across[start..=start + right] {
                *slot = (*slot).max(ink);
            }
        }
        let mut smeared = vec![0u8; wide * tall];
        for (index, &ink) in across.iter().enumerate() {
            let (col, row) = (index % wide, index / wide);
            for dy in 0..=up {
                let slot = &mut smeared[(row + dy) * wide + col];
                *slot = (*slot).max(ink);
            }
        }
        // Cells are `n` supersampled pixels square, counted from the pen rightward and from the
        // baseline upward.
        let size = |span: usize| i32::try_from(span).unwrap_or(i32::MAX);
        let (xmin, ymin) = (self.xmin.div_euclid(n), self.ymin.div_euclid(n));
        let lead = usize::try_from(self.xmin.rem_euclid(n)).unwrap_or(0);
        let top = self.ymin.saturating_add(size(tall));
        let top_cell = top.saturating_add(n - 1).div_euclid(n);
        let headroom = usize::try_from(top_cell.saturating_mul(n) - top).unwrap_or(0);
        let cell = usize::try_from(n).unwrap_or(1).max(1);
        let width = (lead + wide).div_ceil(cell);
        let height = usize::try_from(top_cell - ymin).unwrap_or(0);
        let mut sums = vec![0u32; width * height];
        for (index, &ink) in smeared.iter().enumerate() {
            let (col, row) = (index % wide, index / wide);
            sums[(row + headroom) / cell * width + (col + lead) / cell] += u32::from(ink);
        }
        let area = u32::try_from(cell * cell).unwrap_or(1);
        Self {
            xmin,
            ymin,
            width,
            height,
            coverage: sums
                .into_iter()
                .map(|sum| u8::try_from((sum + area / 2) / area).unwrap_or(u8::MAX))
                .collect(),
        }
    }

    /// The glyph with its stems thickened by `delta` pixels per side (clamped to
    /// 0..=1), the sub-pixel growth of GDI's synthetic weight: each pixel gains
    /// `delta` of the coverage it lacks in proportion to its strongest 4-neighbour,
    /// so a stem's half-maximum width grows by `2 * delta` and solid interiors and
    /// empty space stay as they are. The bitmap grows by a pixel on every side for
    /// the ink that spills over its edge.
    pub(super) fn thickened(&self, delta: f32) -> Self {
        self.grown_by(delta, true)
    }

    /// [`Self::thickened`] sideways only, by any `delta` of 0 or more pixels per side: the
    /// stems grow and the glyph's height stays.
    pub(super) fn widened(&self, mut delta: f32) -> Self {
        let mut wide = self.grown_by(delta.min(1.0), false);
        delta -= 1.0;
        while delta > 0.0 {
            wide = wide.grown_by(delta.min(1.0), false);
            delta -= 1.0;
        }
        wide
    }

    fn grown_by(&self, delta: f32, vertical: bool) -> Self {
        let weight = dilation_weight(delta);
        let rise = usize::from(vertical);
        let (width, height) = (self.width + 2, self.height + 2 * rise);
        let at = |col: usize, row: usize| -> u32 {
            // Pixels of the source bitmap sit one cell in; outside it is empty.
            match (col.checked_sub(1), row.checked_sub(rise)) {
                (Some(c), Some(r)) if c < self.width && r < self.height => {
                    u32::from(self.coverage[r * self.width + c])
                }
                _ => 0,
            }
        };
        let mut coverage = vec![0u8; width * height];
        for row in 0..height {
            for col in 0..width {
                let own = at(col, row);
                let near = [
                    at(col + 1, row),
                    if col > 0 { at(col - 1, row) } else { 0 },
                    if vertical { at(col, row + 1) } else { 0 },
                    if vertical && row > 0 {
                        at(col, row - 1)
                    } else {
                        0
                    },
                ]
                .into_iter()
                .max()
                .unwrap_or(0);
                // `weight` is in 1/256ths, coverage and `near` in 1/255ths.
                let gain = (weight * (255 - own) * near + 128 * 255) / (256 * 255);
                coverage[row * width + col] =
                    u8::try_from((own + gain).min(255)).unwrap_or(u8::MAX);
            }
        }
        Self {
            xmin: self.xmin - 1,
            ymin: self.ymin - i32::from(vertical),
            width,
            height,
            coverage,
        }
    }
}

/// The offsets an outline of `width` pixels blends a smoothed glyph at, as half-widths by row:
/// `[|dy|]` is how far that row reaches either side. Only the widths measured have one: 1 is the
/// eight neighbours, 4 the offsets with `dx² + dy² <= 20`.
pub(super) fn blended_rows(width: u8) -> Option<&'static [usize]> {
    match width {
        1 => Some(&[1, 1]),
        4 => Some(&[4, 4, 4, 3, 2]),
        _ => None,
    }
}

/// The half-widths of the discs [`Raster::dilated`] grows a glyph by, for every radius up to
/// [`MAX_BORDER_WIDTH`]: `DISC_HALF_WIDTHS[r][|dy|]` is how far row `dy` of the disc of radius `r`
/// reaches either side of its middle, the largest `dx` with `dx² + dy² <= r²`.
const DISC_HALF_WIDTHS: [[u8; DISC_SIZE]; DISC_SIZE] = disc_half_widths();

/// Radii `0..=MAX_BORDER_WIDTH`.
const DISC_SIZE: usize = MAX_BORDER_WIDTH as usize + 1;

const fn disc_half_widths() -> [[u8; DISC_SIZE]; DISC_SIZE] {
    let mut table = [[0u8; DISC_SIZE]; DISC_SIZE];
    let mut r = 0;
    while r < DISC_SIZE {
        let mut dy = 0;
        while dy <= r {
            let mut half: u8 = 0;
            while (half as usize + 1) * (half as usize + 1) + dy * dy <= r * r {
                half += 1;
            }
            table[r][dy] = half;
            dy += 1;
        }
        r += 1;
    }
    table
}

/// `delta` pixels (clamped to 0..=1) in 256ths.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn dilation_weight(delta: f32) -> u32 {
    // In 0.0..=256.0 after the clamp, so the cast cannot truncate or wrap.
    (delta.clamp(0.0, 1.0) * 256.0).round() as u32
}
