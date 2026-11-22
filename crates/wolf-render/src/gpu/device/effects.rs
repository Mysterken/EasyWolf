//! The arguments and pipeline of each [`Effect`].

use super::pipelines::EffectPipelines;
use super::textures::Resident;
use crate::gpu::draw_list::Effect;
use crate::gpu::layout::EffectParams;

/// A rule transition's mask, resolved in the mask atlas.
#[derive(Debug, Clone, Copy)]
pub(super) struct RuleSource {
    pub(super) resident: Resident,
    pub(super) size: (u32, u32),
}

fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// The [`EffectParams`] `effect.wgsl` reads for `effect`.
pub(super) fn params(effect: &Effect, rule: Option<&RuleSource>) -> EffectParams {
    let mut params = EffectParams::default();
    match *effect {
        Effect::Tone(offsets) => {
            let factor = |offset: i32| offset.saturating_add(255).max(0);
            params.a = [
                factor(offsets[0]),
                factor(offsets[1]),
                factor(offsets[2]),
                0,
            ];
        }
        Effect::Flash { color, alpha } => {
            params.a = [
                i32::from(color[0]),
                i32::from(color[1]),
                i32::from(color[2]),
                i32::from(alpha),
            ];
        }
        Effect::Transition { alpha, .. } => params.a[0] = i32::from(alpha),
        Effect::RuleTransition { alpha, .. } => {
            params.a[0] = i32::from(alpha);
            if let Some(rule) = rule {
                let (x, y) = rule.resident.origin;
                params.b = [
                    signed(x),
                    signed(y),
                    signed(rule.size.0),
                    signed(rule.size.1),
                ];
            }
        }
        Effect::Zoom {
            center,
            percent,
            outside,
            bilinear,
        } => {
            params.a = [center.0, center.1, percent.max(1), i32::from(bilinear)];
            params.b = [
                i32::from(outside.r),
                i32::from(outside.g),
                i32::from(outside.b),
                i32::from(outside.a),
            ];
        }
        Effect::Capture(_) => {}
    }
    params
}

/// The pipeline drawing `effect` (a capture is a copy and draws nothing; it gets the tone's).
pub(super) const fn pipeline<'p>(
    pipelines: &'p EffectPipelines,
    effect: &Effect,
) -> &'p wgpu::RenderPipeline {
    match effect {
        Effect::Tone(_) | Effect::Capture(_) => &pipelines.tone,
        Effect::Flash { .. } => &pipelines.flash,
        Effect::Transition { .. } => &pipelines.transition,
        Effect::RuleTransition { .. } => &pipelines.rule,
        Effect::Zoom { .. } => &pipelines.zoom,
    }
}
