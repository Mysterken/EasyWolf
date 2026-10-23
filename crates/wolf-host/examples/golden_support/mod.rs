// crates/wolf-host/examples/golden_support/mod.rs
//! Pixel diffing against native `Game.exe` goldens, shared by `audit_mad_father`
//! and `golden_compare`: the similarity score of a checkpoint
//! (section 6), the plain diff and the image helpers.

use std::path::Path;

use wolf_render::FrameBuffer;

/// The per-channel difference below which two pixels count as equal:
/// Direct3D 9 rasterization rounds a blend by one or two levels off the
/// software blend.
pub const CHANNEL_TOLERANCE: u8 = 2;

/// Side of the aligned blocks the font allowance judges.
pub const BLOCK: u32 = 4;

/// The most a block's mean colour may differ from the native block's, per channel,
/// for its differing pixels to be forgiven.
pub const BLOCK_TOLERANCE: u32 = 12;

/// The similarity a checkpoint passes at, in tenths of a percent (98.0 %).
pub const PASS_THRESHOLD_TENTHS: u64 = 980;

/// A checkpoint is inconclusive when fewer than this share of its frame (1 in 2) is judged.
pub const MIN_JUDGED_DENOMINATOR: u64 = 2;

/// Mask colours: native runs disagree (blue), forgiven by the font allowance (amber), miss (red).
pub const VOLATILE_COLOR: [u8; 4] = [40, 90, 255, 255];
pub const FORGIVEN_COLOR: [u8; 4] = [255, 160, 0, 255];
pub const MISS_COLOR: [u8; 4] = [255, 0, 0, 255];

/// What a checkpoint shows, as a label only: the verdict ignores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneClass {
    /// Nothing animates: room geometry and standing actors.
    Static,
    /// A message window.
    Text,
    /// Ambient light auras that cycle their opacity.
    Light,
    /// Floating particles or a scrolling backdrop.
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
}

/// How a scored checkpoint ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    /// Too little of the frame could be judged.
    Inconclusive,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Inconclusive => "inconclusive",
        }
    }
}

/// The similarity of an engine frame to a golden (section 6).
#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    /// Pixels in the frame.
    pub total: usize,
    /// Pixels where a repeat native capture differs from the golden: not judged.
    pub volatile: usize,
    /// Differing judged pixels, before the font allowance.
    pub exact_misses: usize,
    /// Differing judged pixels the font allowance forgives.
    pub forgiven: usize,
    /// Differing judged pixels that stay.
    pub misses: usize,
    /// 100 x (1 - misses / judged).
    pub similarity: f64,
    /// The same without the font allowance.
    pub exact_similarity: f64,
    /// The judged share of the frame, in percent.
    pub judged_percent: f64,
    pub verdict: Verdict,
}

impl Score {
    pub fn judged(&self) -> usize {
        self.total - self.volatile
    }
}

/// Scores `engine` against `golden`, leaving out the pixels where any of the native `runs`
/// differs from the golden. Also returns the diff mask: the golden dimmed, volatile pixels
/// blue, forgiven ones amber, misses red. `Err` when the engine frame and the golden differ
/// in size (runs of another size are ignored).
pub fn score(
    engine: &image::RgbaImage,
    golden: &image::RgbaImage,
    runs: &[image::RgbaImage],
) -> Result<(Score, image::RgbaImage), String> {
    if engine.dimensions() != golden.dimensions() {
        return Err(format!(
            "size mismatch: engine {}x{}, native {}x{}",
            engine.width(),
            engine.height(),
            golden.width(),
            golden.height()
        ));
    }
    let (width, height) = golden.dimensions();
    let runs: Vec<_> = runs
        .iter()
        .filter(|run| run.dimensions() == golden.dimensions())
        .collect();
    let cells = (width as usize) * (height as usize);
    let at = |x: u32, y: u32| (y as usize) * (width as usize) + x as usize;
    let mut volatile = vec![false; cells];
    let mut differs = vec![false; cells];
    for (x, y, native) in golden.enumerate_pixels() {
        if runs
            .iter()
            .any(|run| pixel_differs(run.get_pixel(x, y), native))
        {
            volatile[at(x, y)] = true;
        } else {
            differs[at(x, y)] = pixel_differs(engine.get_pixel(x, y), native);
        }
    }

    // A differing pixel is forgiven when its block holds as much colour as the native block.
    let mut forgiven = vec![false; cells];
    for by in (0..height).step_by(BLOCK as usize) {
        for bx in (0..width).step_by(BLOCK as usize) {
            let block = (by..(by + BLOCK).min(height))
                .flat_map(|y| (bx..(bx + BLOCK).min(width)).map(move |x| (x, y)))
                .filter(|&(x, y)| !volatile[at(x, y)]);
            let (mut count, mut sums) = (0u32, [0i64; 3]);
            let mut bad = Vec::new();
            for (x, y) in block {
                count += 1;
                bad.extend(differs[at(x, y)].then_some((x, y)));
                let (e, g) = (engine.get_pixel(x, y), golden.get_pixel(x, y));
                for (c, sum) in sums.iter_mut().enumerate() {
                    *sum += i64::from(e[c]) - i64::from(g[c]);
                }
            }
            let tolerance = i64::from(BLOCK_TOLERANCE) * i64::from(count);
            if !bad.is_empty() && sums.iter().all(|sum| sum.abs() <= tolerance) {
                for (x, y) in bad {
                    forgiven[at(x, y)] = true;
                }
            }
        }
    }

    let count_of = |flags: &[bool]| flags.iter().filter(|&&flag| flag).count();
    let (volatile_px, exact_misses) = (count_of(&volatile), count_of(&differs));
    let forgiven_px = count_of(&forgiven);
    let misses = exact_misses - forgiven_px;
    let (total, judged) = (cells, cells - volatile_px);
    let percent = |misses: usize| {
        if judged == 0 {
            0.0
        } else {
            100.0 * (judged - misses) as f64 / judged as f64
        }
    };
    // Integer arithmetic: a checkpoint exactly at the threshold passes.
    let verdict = if (judged as u64) * MIN_JUDGED_DENOMINATOR < total as u64 {
        Verdict::Inconclusive
    } else if ((judged - misses) as u64) * 1000 >= PASS_THRESHOLD_TENTHS * (judged as u64) {
        Verdict::Pass
    } else {
        Verdict::Fail
    };

    let mut mask = image::RgbaImage::new(width, height);
    for (x, y, pixel) in mask.enumerate_pixels_mut() {
        let i = at(x, y);
        let g = golden.get_pixel(x, y);
        *pixel = image::Rgba(if volatile[i] {
            VOLATILE_COLOR
        } else if forgiven[i] {
            FORGIVEN_COLOR
        } else if differs[i] {
            MISS_COLOR
        } else {
            [g[0] / 3, g[1] / 3, g[2] / 3, 255]
        });
    }
    let score = Score {
        total,
        volatile: volatile_px,
        exact_misses,
        forgiven: forgiven_px,
        misses,
        similarity: percent(misses),
        exact_similarity: percent(exact_misses),
        judged_percent: 100.0 * judged as f64 / total.max(1) as f64,
        verdict,
    };
    Ok((score, mask))
}

/// The repeat native captures of checkpoint `name`: `goldens/runs/run*/NAME.png`.
pub fn native_runs(goldens: &Path, name: &str) -> Vec<image::RgbaImage> {
    let Ok(runs) = std::fs::read_dir(goldens.join("runs")) else {
        return Vec::new();
    };
    runs.filter_map(Result::ok)
        .filter_map(|run| image::open(run.path().join(format!("{name}.png"))).ok())
        .map(|image| image.to_rgba8())
        .collect()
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

    const BLACK: image::Rgba<u8> = image::Rgba([0, 0, 0, 255]);
    const WHITE: image::Rgba<u8> = image::Rgba([255, 255, 255, 255]);

    fn solid(width: u32, height: u32, pixel: image::Rgba<u8>) -> image::RgbaImage {
        image::RgbaImage::from_pixel(width, height, pixel)
    }

    /// `image` with `count` pixels of the first row painted white.
    fn with_white(mut image: image::RgbaImage, count: u32) -> image::RgbaImage {
        for x in 0..count {
            image.put_pixel(x, 0, WHITE);
        }
        image
    }

    #[test]
    fn identical_frames_score_a_hundred() {
        let frame = solid(16, 16, BLACK);
        let (score, mask) = score(&frame, &frame, &[]).unwrap();
        assert_eq!(score.similarity, 100.0);
        assert_eq!(score.exact_similarity, 100.0);
        assert_eq!(score.judged_percent, 100.0);
        assert_eq!(score.verdict, Verdict::Pass);
        assert_eq!(mask.get_pixel(3, 3).0, [0, 0, 0, 255]);
    }

    #[test]
    fn a_difference_within_the_channel_tolerance_is_equal() {
        let golden = solid(8, 8, image::Rgba([100, 100, 100, 255]));
        let engine = solid(8, 8, image::Rgba([102, 98, 100, 255]));
        assert_eq!(score(&engine, &golden, &[]).unwrap().0.exact_misses, 0);
        let engine = solid(8, 8, image::Rgba([103, 100, 100, 255]));
        assert_eq!(score(&engine, &golden, &[]).unwrap().0.exact_misses, 64);
    }

    #[test]
    fn pixels_a_native_run_disagrees_on_are_not_judged() {
        // 4 x 4: the whole first row differs in the engine and in the repeat run.
        let golden = solid(4, 4, BLACK);
        let engine = with_white(golden.clone(), 4);
        let run = with_white(golden.clone(), 4);
        let (score, mask) = score(&engine, &golden, &[run]).unwrap();
        assert_eq!((score.volatile, score.judged()), (4, 12));
        assert_eq!((score.exact_misses, score.misses), (0, 0));
        assert_eq!(score.judged_percent, 75.0);
        assert_eq!(score.similarity, 100.0);
        assert_eq!(mask.get_pixel(2, 0).0, VOLATILE_COLOR);
        // A run that agrees with the golden makes nothing volatile.
        let (score, _) = super::score(&engine, &golden, std::slice::from_ref(&golden)).unwrap();
        assert_eq!((score.volatile, score.exact_misses), (0, 4));
    }

    #[test]
    fn a_run_within_the_tolerance_of_the_golden_is_not_volatile() {
        let golden = solid(4, 4, image::Rgba([50, 50, 50, 255]));
        let run = solid(4, 4, image::Rgba([52, 48, 50, 255]));
        assert_eq!(score(&golden, &golden, &[run]).unwrap().0.volatile, 0);
    }

    #[test]
    fn ink_that_moves_inside_a_block_is_forgiven() {
        // One block of a 16 x 16 frame: the native ink is on its left column, the engine's on the
        // next, so 8 pixels differ and the block holds the same amount of ink.
        let mut golden = solid(16, 16, BLACK);
        let mut engine = golden.clone();
        for y in 0..4 {
            golden.put_pixel(0, y, WHITE);
            engine.put_pixel(1, y, WHITE);
        }
        let (score, mask) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(
            (score.exact_misses, score.forgiven, score.misses),
            (8, 8, 0)
        );
        assert_eq!(score.similarity, 100.0);
        assert!(score.exact_similarity < 100.0);
        assert_eq!(mask.get_pixel(0, 0).0, FORGIVEN_COLOR);
        assert_eq!(mask.get_pixel(1, 0).0, FORGIVEN_COLOR);
    }

    #[test]
    fn ink_that_moves_six_pixels_is_not_forgiven() {
        let mut golden = solid(16, 16, BLACK);
        let mut engine = golden.clone();
        for y in 0..4 {
            golden.put_pixel(0, y, WHITE);
            engine.put_pixel(6, y, WHITE);
        }
        let (score, mask) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(
            (score.exact_misses, score.forgiven, score.misses),
            (8, 0, 8)
        );
        assert_eq!(score.similarity, score.exact_similarity);
        assert_eq!(mask.get_pixel(0, 0).0, MISS_COLOR);
        assert_eq!(mask.get_pixel(6, 0).0, MISS_COLOR);
    }

    #[test]
    fn the_block_mean_leaves_out_volatile_pixels() {
        // The only white pixel of the block is volatile in the native runs, so the engine's
        // ink elsewhere in the block has nothing to be balanced by.
        let golden = solid(4, 4, BLACK);
        let mut engine = golden.clone();
        engine.put_pixel(0, 0, WHITE);
        engine.put_pixel(1, 0, WHITE);
        let mut run = golden.clone();
        run.put_pixel(0, 0, WHITE);
        let (score, _) = score(&engine, &golden, &[run]).unwrap();
        assert_eq!(
            (score.volatile, score.exact_misses, score.misses),
            (1, 1, 1)
        );
    }

    /// A 100 x 100 frame of `misses` isolated white pixels (one per 4 x 4 block row at most
    /// would be forgiven, so the engine's ink is far above the block tolerance).
    fn frame_with_misses(misses: u32) -> (image::RgbaImage, image::RgbaImage) {
        let golden = solid(100, 100, BLACK);
        let mut engine = golden.clone();
        // Whole 4 x 4 white blocks (16 px each, mean 255), so nothing is forgiven.
        let mut left = misses;
        'fill: for by in (0..100).step_by(4) {
            for bx in (0..100).step_by(4) {
                for y in by..by + 4 {
                    for x in bx..bx + 4 {
                        if left == 0 {
                            break 'fill;
                        }
                        engine.put_pixel(x, y, WHITE);
                        left -= 1;
                    }
                }
            }
        }
        (engine, golden)
    }

    #[test]
    fn a_checkpoint_passes_at_exactly_98_percent() {
        let (engine, golden) = frame_with_misses(200);
        let (score, _) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(score.misses, 200);
        assert_eq!(score.similarity, 98.0);
        assert_eq!(score.verdict, Verdict::Pass);
    }

    #[test]
    fn a_checkpoint_fails_just_below_98_percent() {
        let (engine, golden) = frame_with_misses(201);
        let (score, _) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(score.misses, 201);
        assert!(score.similarity < 98.0 && score.similarity > 97.9);
        assert_eq!(score.verdict, Verdict::Fail);
    }

    #[test]
    fn a_checkpoint_with_under_half_its_frame_judged_is_inconclusive() {
        // 10 x 10: 51 volatile pixels leave 49 % judged, 50 leave exactly half.
        let golden = solid(10, 10, BLACK);
        let volatile = |count: u32| {
            let mut run = golden.clone();
            for i in 0..count {
                run.put_pixel(i % 10, i / 10, WHITE);
            }
            run
        };
        let (score, _) = score(&golden, &golden, &[volatile(51)]).unwrap();
        assert_eq!((score.judged(), score.verdict), (49, Verdict::Inconclusive));
        let (score, _) = super::score(&golden, &golden, &[volatile(50)]).unwrap();
        assert_eq!((score.judged(), score.verdict), (50, Verdict::Pass));
    }

    #[test]
    fn frames_of_different_sizes_cannot_be_scored() {
        let error = score(&solid(8, 8, BLACK), &solid(8, 9, BLACK), &[]).unwrap_err();
        assert!(error.contains("8x8") && error.contains("8x9"), "{error}");
    }

    #[test]
    fn a_native_run_of_another_size_is_ignored() {
        let frame = solid(8, 8, BLACK);
        let (score, _) = score(&frame, &frame, &[solid(4, 4, WHITE)]).unwrap();
        assert_eq!(score.volatile, 0);
    }
}
