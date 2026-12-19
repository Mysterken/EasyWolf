//! The arguments and pipeline of each [`Effect`].

use super::pipelines::EffectKind;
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
            let factor = |offset: i32| offset.min(0).saturating_add(255).max(0);
            params.a = [
                factor(offsets[0]),
                factor(offsets[1]),
                factor(offsets[2]),
                0,
            ];
            // The brightening part is added after the scale.
            let add = |offset: i32| offset.clamp(0, 255);
            params.b = [add(offsets[0]), add(offsets[1]), add(offsets[2]), 0];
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
        Effect::Upscale(factor) => params.a[0] = signed(factor.max(1)),
        Effect::Capture(_) | Effect::Paste { .. } => {}
    }
    params
}

/// The pipeline drawing `effect`; `None` for a capture and a paste, which are copies that draw
/// nothing.
pub(super) const fn kind(effect: &Effect) -> Option<EffectKind> {
    match effect {
        Effect::Tone(_) => Some(EffectKind::Tone),
        Effect::Flash { .. } => Some(EffectKind::Flash),
        Effect::Transition { .. } => Some(EffectKind::Transition),
        Effect::RuleTransition { .. } => Some(EffectKind::Rule),
        Effect::Upscale(_) => Some(EffectKind::Upscale),
        Effect::Capture(_) | Effect::Paste { .. } => None,
    }
}
