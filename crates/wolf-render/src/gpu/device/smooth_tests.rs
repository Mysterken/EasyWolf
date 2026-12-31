//! The pipeline for quads at fractions of a pixel (`FLOAT_ONLY`) draws byte for byte what the
//! general one draws, over everything such a quad can carry, and is not used for a draw holding
//! any other kind of quad. Skips without a `wgpu` adapter.

use wolf_core::picture::BlendMode;

use super::pipelines::PipelineKind;
use super::tests::{patterned, renderer};
use super::*;
use crate::gpu::key::TextureKey;
use crate::gpu::{Filter, Paint, Quad, RowBand, Shape};
use crate::texture::{Rect, Texture};

const TARGET: (u32, u32) = (317, 233);
const CLEAR: Color = Color::rgb(90, 140, 40);
const BLENDS: [BlendMode; 4] = [
    BlendMode::Normal,
    BlendMode::Add,
    BlendMode::Subtract,
    BlendMode::Multiply,
];
/// The filters that do not paint a texel before mixing it (those are `PRE_TONE`).
const FILTERS: [Filter; 3] = [Filter::Nearest, Filter::Bilinear, Filter::SharpBilinear];

/// A small deterministic generator, so a failure names a repeatable case.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % n
    }

    /// A position or length in `low..high` pixels, mostly off the pixel grid.
    fn pixels(&mut self, low: i32, high: i32) -> f32 {
        let span = u64::from(high.abs_diff(low)) * 256;
        let steps = i32::try_from(self.below(span)).unwrap();
        #[expect(clippy::cast_precision_loss, reason = "small test coordinates")]
        let value = low as f32 + steps as f32 / 256.0;
        value
    }
}

/// The textures of a case: one with every kind of alpha, one large enough to lie outside the
/// atlas, and a coverage mask.
struct Art {
    small: Texture,
    large: Texture,
    mask: Vec<u8>,
}

const MASK_SIZE: (u32, u32) = (23, 19);

fn art() -> Art {
    let mask = (0..MASK_SIZE.0 * MASK_SIZE.1)
        .map(|i| [0, 255, 128, 1, 254][(i % 5) as usize] ^ u8::try_from(i % 3).unwrap())
        .collect();
    Art {
        small: patterned(41, 29, 11),
        large: patterned(1030, 70, 12),
        mask,
    }
}

/// One random quad at fractions of a pixel: any cell (past the texture's edge too), any box
/// (partly or wholly off the target, smaller and larger than its cell), flips, brightness,
/// opacity, premultiplied or not, a picture or a mask.
fn float_quad<'a>(
    rng: &mut Rng,
    list: &mut DrawList<'a>,
    art: &'a Art,
    blend: BlendMode,
    filter: Filter,
) -> Quad {
    let kind = rng.below(6);
    let (texture, size) = match kind {
        0 => {
            let key = TextureKey::of_mask(MASK_SIZE, &art.mask);
            (list.mask(key, MASK_SIZE, &art.mask), MASK_SIZE)
        }
        1 => (
            list.texture_by_content(&art.large),
            (art.large.width, art.large.height),
        ),
        _ => (
            list.texture_by_content(&art.small),
            (art.small.width, art.small.height),
        ),
    };
    let within = |rng: &mut Rng, edge: u32| u32::try_from(rng.below(u64::from(edge))).unwrap();
    let cell = if rng.below(3) == 0 {
        Rect::new(0, 0, size.0, size.1)
    } else {
        let (x, y) = (within(rng, size.0 - 1), within(rng, size.1 - 1));
        // Some cells run past the texture, where texels read as transparent.
        let width = 1 + within(rng, size.0 - x + 4);
        let height = 1 + within(rng, size.1 - y + 4);
        Rect::new(x, y, width, height)
    };
    let at = (rng.pixels(-120, 300), rng.pixels(-90, 220));
    let shown = (rng.pixels(1, 360), rng.pixels(1, 260));
    let byte = |rng: &mut Rng| u32::try_from(rng.below(511)).unwrap();
    let paint = Paint {
        bright: if rng.below(3) == 0 {
            [255; 3]
        } else {
            [byte(rng), byte(rng), byte(rng)]
        },
        opacity: [255, 0, 1, 128, 254][usize::try_from(rng.below(5)).unwrap()],
        blend,
        premul: rng.below(2) == 0,
        centre: rng.below(2) == 0,
    };
    Quad {
        texture,
        cell,
        shape: Shape::FloatAxis {
            at,
            size: shown,
            flip: (rng.below(2) == 0, rng.below(2) == 0),
        },
        filter,
        paint,
        mask_color: [200, 31, 117],
        band: None,
    }
}

/// `list` drawn by a new renderer, with the smooth pipeline allowed or not.
fn drawn(list: &DrawList<'_>, general_only: bool) -> Option<(GpuRenderer, FrameBuffer)> {
    let mut gpu = renderer()?;
    gpu.general_only = general_only;
    gpu.render(list, TARGET);
    let frame = gpu.read_back().expect("a frame was drawn");
    Some((gpu, frame))
}

fn smooth_built(gpu: &GpuRenderer) -> Vec<BlendMode> {
    BLENDS
        .into_iter()
        .filter(|&blend| gpu.pipelines.is_built(PipelineKind::Smooth(blend)))
        .collect()
}

/// Draws `list` both ways and returns the blends whose smooth pipeline the first used.
fn assert_same(list: &DrawList<'_>, case: &str) -> Option<Vec<BlendMode>> {
    let (smooth, a) = drawn(list, false)?;
    let (general, b) = drawn(list, true)?;
    assert_eq!(smooth_built(&general), [], "{case}: the switch is off");
    let differing = a
        .pixels
        .iter()
        .zip(&b.pixels)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 0, "{case}: pixels differ");
    Some(smooth_built(&smooth))
}

/// Every blend and filter, a few hundred random quads each, alone and several overlapping.
#[test]
fn every_kind_of_float_quad_is_drawn_the_same() {
    let art = art();
    let mut rng = Rng(7);
    let mut touched = 0;
    for blend in BLENDS {
        for filter in FILTERS {
            for case in 0..16 {
                let mut list = DrawList::new(CLEAR);
                let quads = if case % 2 == 0 { 1 } else { 12 };
                for _ in 0..quads {
                    let quad = float_quad(&mut rng, &mut list, &art, blend, filter);
                    list.push(quad);
                }
                let case = format!("{blend:?} {filter:?} case {case}");
                let Some(used) = assert_same(&list, &case) else {
                    return;
                };
                assert!(used.is_empty() || used == [blend], "{case}: {used:?}");
                touched += usize::from(used == [blend]);
            }
        }
    }
    // A list whose every quad fell outside the target draws nothing and builds nothing.
    assert!(touched > 150, "only {touched} cases drew through it");
}

/// Overlapping quads of every blend and filter in one list, one draw after another.
#[test]
fn mixed_blends_and_filters_are_drawn_the_same() {
    let art = art();
    let mut rng = Rng(99);
    for case in 0..32 {
        let mut list = DrawList::new(CLEAR);
        for _ in 0..24 {
            let blend = BLENDS[usize::try_from(rng.below(4)).unwrap()];
            let filter = FILTERS[usize::try_from(rng.below(3)).unwrap()];
            let quad = float_quad(&mut rng, &mut list, &art, blend, filter);
            list.push(quad);
        }
        if assert_same(&list, &format!("case {case}")).is_none() {
            return;
        }
    }
}

/// A draw that holds one quad the smooth pipeline leaves out goes to the general one whole.
#[test]
fn a_draw_with_another_kind_of_quad_is_not_smooth() {
    let art = art();
    let mut rng = Rng(3);
    let at_pixels = Shape::Axis {
        at: (10, 12),
        size: (60, 40),
        flip: (false, false),
    };
    let turned = Shape::Affine {
        corners: [(20.0, 5.0), (90.0, 30.0), (8.0, 60.0), (78.0, 85.0)],
        clip: true,
    };
    let band = Some(RowBand {
        from_row: 9,
        opacity: 80,
    });
    let same_box = Shape::FloatAxis {
        at: (4.5, 6.25),
        size: (90.0, 66.0),
        flip: (false, false),
    };
    let others = [
        ("at whole pixels", at_pixels, Filter::Nearest, None),
        ("rotated", turned, Filter::Nearest, None),
        ("toned bilinear", same_box, Filter::BilinearToned, None),
        ("toned sharp", same_box, Filter::SharpBilinearToned, None),
        ("banded", same_box, Filter::SharpBilinear, band),
    ];
    for (name, shape, filter, band) in others {
        for other_first in [true, false] {
            let mut list = DrawList::new(CLEAR);
            let mut quads = [
                float_quad(
                    &mut rng,
                    &mut list,
                    &art,
                    BlendMode::Normal,
                    Filter::SharpBilinear,
                ),
                float_quad(
                    &mut rng,
                    &mut list,
                    &art,
                    BlendMode::Normal,
                    Filter::SharpBilinear,
                ),
            ];
            let texture = list.texture_by_content(&art.small);
            let other = Quad {
                texture,
                cell: Rect::new(0, 0, art.small.width, art.small.height),
                shape,
                filter,
                paint: Paint::with_opacity(200),
                mask_color: [0; 3],
                band,
            };
            // Both on screen, in the same texture as the other quad, so they share its draw.
            for quad in &mut quads {
                quad.texture = texture;
                quad.cell = other.cell;
                quad.shape = same_box;
            }
            if other_first {
                list.push(other);
            }
            for quad in quads {
                list.push(quad);
            }
            if !other_first {
                list.push(other);
            }
            let Some((gpu, _)) = drawn(&list, false) else {
                return;
            };
            assert_eq!(
                gpu.stats().draw_calls,
                1,
                "{name}: one draw holds all three"
            );
            assert_eq!(smooth_built(&gpu), [], "{name}, first: {other_first}");
            assert_same(&list, name);
        }
    }
}
