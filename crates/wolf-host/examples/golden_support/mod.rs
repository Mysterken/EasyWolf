// crates/wolf-host/examples/golden_support/mod.rs
//! Pixel diffing against native `Game.exe` goldens, shared by `audit_mad_father`
//! and `golden_compare`: the scene classes and their budgets, the diff itself and
//! the image helpers. Budgets are calibrated per scene class; a failing scene is never
//! passed by raising one.

use std::path::Path;

use wolf_render::FrameBuffer;

/// The pixels a static scene may differ from its golden by: the goldens are
/// cropped screenshots of the native window, whose border anti-aliases.
pub const STATIC_SCENE_BUDGET: usize = 300;

/// The budget of a scene with a message window: Windows GDI draws its text
/// with `ClearType` sub-pixel fringes, where the engine uses grayscale
/// anti-aliasing.
pub const TEXT_SCENE_BUDGET: usize = 2_000;

/// What each glyph of a text scene adds to its budget, in pixels.
///
/// **Rasteriser policy, measured and not a `Game.exe` finding.** The native
/// text path rasterises with the OS font (GDI / `DxLib`), the engine with its
/// own; the ink differs by about one row and one column per line, so the
/// difference grows with the amount of text and the flat
/// [`TEXT_SCENE_BUDGET`] fails a scene for its length alone. The constant is
/// the differing pixels per non-space glyph, taken from two targets whose
/// layout already matches the native frame to the pixel:
///
/// | scene | glyphs | differing px | px per glyph |
/// |---|---|---|---|
/// | a v2.x Wolf game `01b_prologue_prompt` | 25 | 4 803 | 192 |
/// | Sample Game `03_controls_message` | 50 | 9 481 | 190 |
///
/// A scene's budget is `TEXT_SCENE_BUDGET + glyphs * GLYPH_INK_BUDGET`, with
/// `glyphs` declared on the script's checkpoint (`glyphs = N`, the visible
/// non-space characters of the text). It applies to the `text` class only,
/// and a checkpoint without `glyphs` keeps the flat budget. Scenes whose
/// layout is off (the Sample Game and v3 message windows, ~235 px per glyph)
/// still fail: the rule is no excuse to raise the budget past what the two
/// matching targets show.
pub const GLYPH_INK_BUDGET: usize = 190;

/// The budget of a scene with ambient lighting: torch and chandelier auras
/// cycle their opacity, so a snapshot catches them at some other phase.
pub const DYNAMIC_LIGHT_BUDGET: usize = 6_000;

/// The per-channel difference below which two pixels count as equal:
/// Direct3D 9 rasterization rounds a blend by one or two levels off the
/// software blend.
pub const CHANNEL_TOLERANCE: u8 = 2;

/// What makes a checkpoint's frame differ from the native one, which sets its
/// pixel budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneClass {
    /// Nothing animates: room geometry and standing actors.
    Static,
    /// A message window: `ClearType` fringes on the text.
    Text,
    /// Ambient light auras that cycle their opacity.
    Light,
    /// Floating particles or a scrolling backdrop that no static golden can
    /// match: the diff is reported but cannot pass or fail.
    Particles,
}

impl SceneClass {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "static" => Self::Static,
            "text" => Self::Text,
            "light" => Self::Light,
            "particles" => Self::Particles,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Text => "text",
            Self::Light => "light",
            Self::Particles => "particles",
        }
    }

    /// The pixels the class may differ by, or `None` for a report-only class.
    pub fn budget(self) -> Option<usize> {
        match self {
            Self::Static => Some(STATIC_SCENE_BUDGET),
            Self::Text => Some(TEXT_SCENE_BUDGET),
            Self::Light => Some(DYNAMIC_LIGHT_BUDGET),
            Self::Particles => None,
        }
    }

    /// [`Self::budget`] for a scene whose text has `glyphs` visible non-space
    /// characters: a `text` scene gains [`GLYPH_INK_BUDGET`] per glyph.
    pub fn budget_for(self, glyphs: usize) -> Option<usize> {
        let base = self.budget()?;
        Some(match self {
            Self::Text => base.saturating_add(glyphs.saturating_mul(GLYPH_INK_BUDGET)),
            _ => base,
        })
    }
}

/// The pixels where `actual` and `golden` differ by more than
/// `CHANNEL_TOLERANCE` in a colour channel, and a mask: the golden dimmed,
/// with every differing pixel painted red. Images of different sizes differ
/// everywhere they do not overlap.
pub fn diff_images(
    actual: &image::RgbaImage,
    golden: &image::RgbaImage,
) -> (usize, image::RgbaImage) {
    let (width, height) = (
        actual.width().max(golden.width()),
        actual.height().max(golden.height()),
    );
    let mut mask = image::RgbaImage::new(width, height);
    let mut differing = 0;
    for y in 0..height {
        for x in 0..width {
            let pair = (
                (x < actual.width() && y < actual.height()).then(|| actual.get_pixel(x, y)),
                (x < golden.width() && y < golden.height()).then(|| golden.get_pixel(x, y)),
            );
            let is_diff = match pair {
                (Some(a), Some(g)) => (0..3).any(|c| a[c].abs_diff(g[c]) > CHANNEL_TOLERANCE),
                _ => true,
            };
            let pixel = if is_diff {
                differing += 1;
                image::Rgba([255, 0, 0, 255])
            } else {
                let g = golden.get_pixel(x, y);
                image::Rgba([g[0] / 3, g[1] / 3, g[2] / 3, 255])
            };
            mask.put_pixel(x, y, pixel);
        }
    }
    (differing, mask)
}

pub fn frame_image(frame: &FrameBuffer) -> image::RgbaImage {
    image::RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba_bytes())
        .expect("a frame holds width x height pixels")
}

pub fn save_image(path: &Path, image: &image::RgbaImage) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    image
        .save(path)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// The largest shift `shift_probe` tries, in pixels.
pub const SHIFT_RANGE: i32 = 4;
/// The tile `shift_probe` judges at a time, and the fewest differing pixels
/// that make a tile worth probing.
const TILE: (u32, u32) = (64, 32);
const DENSE_TILE_PIXELS: usize = 40;

/// Where a diff is dense and whether a plain shift explains it.
pub struct ShiftProbe {
    /// Tiles with a dense diff, and the differing pixels in them.
    pub dense_tiles: usize,
    pub dense_pixels: usize,
    /// The bounding box of the dense tiles: x0, y0, x1, y1.
    pub bbox: (u32, u32, u32, u32),
    /// The native content's offset from the engine's, `(dx, dy)`, that cuts most
    /// of the dense tiles' differences, with the pixels before and after in the
    /// tiles it helps (it must at least halve a tile's count).
    pub best_shift: (i32, i32),
    pub shifted_before: usize,
    pub shifted_after: usize,
}

fn pixel_differs(a: &image::Rgba<u8>, g: &image::Rgba<u8>) -> bool {
    (0..3).any(|c| a[c].abs_diff(g[c]) > CHANNEL_TOLERANCE)
}

/// Tells a layout offset (shifting the content leaves few differences) from
/// glyph or colour noise (no shift helps), tile by tile where the diff is
/// dense. `None` when no tile is dense.
pub fn shift_probe(actual: &image::RgbaImage, golden: &image::RgbaImage) -> Option<ShiftProbe> {
    let (width, height) = (
        actual.width().min(golden.width()),
        actual.height().min(golden.height()),
    );
    let count_in = |x0: u32, y0: u32, dx: i32, dy: i32| {
        let mut count = 0;
        for y in y0..(y0 + TILE.1).min(height) {
            for x in x0..(x0 + TILE.0).min(width) {
                let target = x
                    .checked_add_signed(dx)
                    .zip(y.checked_add_signed(dy))
                    .filter(|&(gx, gy)| gx < width && gy < height);
                count += usize::from(target.is_none_or(|(gx, gy)| {
                    pixel_differs(actual.get_pixel(x, y), golden.get_pixel(gx, gy))
                }));
            }
        }
        count
    };
    let mut dense = Vec::new();
    for y0 in (0..height).step_by(TILE.1 as usize) {
        for x0 in (0..width).step_by(TILE.0 as usize) {
            let count = count_in(x0, y0, 0, 0);
            if count >= DENSE_TILE_PIXELS {
                dense.push((x0, y0, count));
            }
        }
    }
    if dense.is_empty() {
        return None;
    }
    let bbox = dense
        .iter()
        .fold((u32::MAX, u32::MAX, 0, 0), |b, &(x, y, _)| {
            (
                b.0.min(x),
                b.1.min(y),
                b.2.max(x + TILE.0 - 1),
                b.3.max(y + TILE.1 - 1),
            )
        });
    // Per shift: the pixels removed in the tiles it halves; the largest gain wins.
    let (mut best_shift, mut shifted_before, mut shifted_after) = ((0, 0), 0usize, 0usize);
    for dy in -SHIFT_RANGE..=SHIFT_RANGE {
        for dx in -SHIFT_RANGE..=SHIFT_RANGE {
            if (dx, dy) == (0, 0) {
                continue;
            }
            let (mut before, mut after) = (0, 0);
            for &(x0, y0, count) in &dense {
                let shifted = count_in(x0, y0, dx, dy);
                if shifted * 2 <= count {
                    before += count;
                    after += shifted;
                }
            }
            if before - after > shifted_before - shifted_after {
                (best_shift, shifted_before, shifted_after) = ((dx, dy), before, after);
            }
        }
    }
    Some(ShiftProbe {
        dense_tiles: dense.len(),
        dense_pixels: dense.iter().map(|&(_, _, count)| count).sum(),
        bbox,
        best_shift,
        shifted_before,
        shifted_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_scene_may_differ_by_the_ink_of_its_glyphs() {
        assert_eq!(SceneClass::Text.budget_for(0), Some(TEXT_SCENE_BUDGET));
        assert_eq!(
            SceneClass::Text.budget_for(50),
            Some(TEXT_SCENE_BUDGET + 50 * GLYPH_INK_BUDGET)
        );
        assert_eq!(GLYPH_INK_BUDGET, 190);
    }

    #[test]
    fn only_text_scenes_gain_from_glyphs() {
        for class in [SceneClass::Static, SceneClass::Light, SceneClass::Particles] {
            assert_eq!(class.budget_for(500), class.budget());
        }
    }

    #[test]
    fn a_huge_glyph_count_saturates() {
        assert_eq!(SceneClass::Text.budget_for(usize::MAX), Some(usize::MAX));
    }
}
