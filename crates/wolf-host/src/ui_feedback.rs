//! UI micro-acoustics: the semantic cues the launcher and the settings modal raise, and the tiny
//! synthesizer that makes their sounds (component 4).
//!
//! A [`UiCue`] says what happened (a focus step, a switch, a sheet, a launch); it knows nothing of
//! speakers or vibrators. The screens queue cues in a [`CueQueue`] and the front ends drain it once
//! per frame: [`UiSounds`] gives the PCM of each cue, [`cue_gain`] the volume the player's sliders
//! leave it, and [`UiCue::strongest`] picks the one cue a frame is worth (a frame that stepped the
//! focus and opened a sheet plays the sheet's thud, not a tick on top of it). The same cue drives
//! the pad's rumble and the phone's vibration, so the sound, the touch and the picture agree.
//!
//! The sounds are made, not shipped: each is a few partials under an envelope that starts and ends
//! at zero, with the mean taken out, so none clicks or pops. All four together are about 25 KiB of
//! `f32` at 48 kHz and never more than 50 KiB at any rate the synthesizer accepts, and a sound
//! begins with the first sample the mixer pulls, so what the player hears is as quick as the audio
//! output is. Playing them is the front ends' (`native_audio::ui_voice` for the `rodio` ones).

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::audio_volume::Volumes;
use crate::settings::PlayerSettings;

/// What happened on a screen that is worth a sound and a touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiCue {
    /// The focus moved: a card, a tab, a row, a choice. About 6 ms, soft.
    FocusTick,
    /// A switch (or a patch, a favorite) went on or off. About 10 ms.
    ToggleLatch,
    /// A sheet, the settings modal or its drawer opened or closed. About 15 ms, low.
    SheetThud,
    /// A game was launched. About 100 ms, two rising partials.
    LaunchChime,
}

impl UiCue {
    /// Every cue, from the lightest to the strongest.
    pub const ALL: [Self; 4] = [
        Self::FocusTick,
        Self::ToggleLatch,
        Self::SheetThud,
        Self::LaunchChime,
    ];

    /// How long the cue's sound lasts, in milliseconds.
    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::FocusTick => 6,
            Self::ToggleLatch => 10,
            Self::SheetThud => 15,
            Self::LaunchChime => 100,
        }
    }

    /// How much the cue matters when a frame raises several: higher wins.
    const fn weight(self) -> u8 {
        match self {
            Self::FocusTick => 0,
            Self::ToggleLatch => 1,
            Self::SheetThud => 2,
            Self::LaunchChime => 3,
        }
    }

    /// The cue a frame that raised `cues` is worth: the strongest, the first of equals. Several
    /// cues in one frame would play on top of each other (and buzz over each other), so a front end
    /// plays this one. `None` for no cues.
    pub fn strongest(cues: &[Self]) -> Option<Self> {
        cues.iter().copied().reduce(|best, next| {
            if next.weight() > best.weight() {
                next
            } else {
                best
            }
        })
    }
}

/// The cues a screen raised and its front end has not taken yet.
///
/// Raising the cue the last one was changes nothing, and a queue never holds more than
/// [`CueQueue::LIMIT`]: a screen nobody drains does not grow, and a held key does not stack.
#[derive(Debug, Default, Clone)]
pub struct CueQueue {
    pending: Vec<UiCue>,
}

impl CueQueue {
    /// The most cues a queue keeps between two drains.
    pub const LIMIT: usize = 8;

    /// An empty queue.
    pub const fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    /// Raises `cue`.
    pub fn push(&mut self, cue: UiCue) {
        if self.pending.last() != Some(&cue) && self.pending.len() < Self::LIMIT {
            self.pending.push(cue);
        }
    }

    /// Raises each of `cues` in turn.
    pub fn extend(&mut self, cues: impl IntoIterator<Item = UiCue>) {
        for cue in cues {
            self.push(cue);
        }
    }

    /// Whether nothing is waiting.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Forgets what is waiting.
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    /// What was raised since the last call, in order.
    pub fn take(&mut self) -> Vec<UiCue> {
        std::mem::take(&mut self.pending)
    }
}

/// The volume (`0.0..=1.0`) a UI cue plays at under the player's settings: `master x se`, the
/// sound effects' own. `None` when the player muted it (the `UI Sounds` switch off, or either
/// slider at zero), so no sound is made at all. The switch mutes only the engine's own cues: a
/// game's sound effects never ask for this gain.
pub fn cue_gain(settings: &PlayerSettings) -> Option<f32> {
    if !settings.ui_sounds {
        return None;
    }
    let gain = Volumes::from_settings(settings).effects();
    (gain > 0.0).then_some(gain)
}

/// The lowest rate a cue is made at, in Hz.
pub const MIN_RATE: u32 = 8_000;

/// The highest rate a cue is made at, in Hz; the four cues are then under 50 KiB.
pub const MAX_RATE: u32 = 96_000;

/// The rate cues are made at when the output's is not known, in Hz.
pub const DEFAULT_RATE: u32 = 48_000;

/// One sine partial of a cue, gliding from `from` to `to` Hz over the cue's length.
struct Partial {
    from: f32,
    to: f32,
    level: f32,
}

/// How one cue is made.
struct Recipe {
    partials: &'static [Partial],
    /// The fade-in, in microseconds: short, so the sound is on at once, but never a step.
    attack_us: u32,
    /// The fade-out, in tenths of the cue's length.
    release_tenths: u32,
    /// The time constant of the decay, in tenths of the cue's length.
    decay_tenths: u32,
    /// The highest sample, before the player's volume.
    peak: f32,
}

impl UiCue {
    /// How the cue is made.
    const fn recipe(self) -> Recipe {
        match self {
            // A dry, high tick: one partial falling a little.
            Self::FocusTick => Recipe {
                partials: &[Partial {
                    from: 2_600.0,
                    to: 2_000.0,
                    level: 1.0,
                }],
                attack_us: 400,
                release_tenths: 5,
                decay_tenths: 3,
                peak: 0.28,
            },
            // A latch: a falling fundamental with its octave on top.
            Self::ToggleLatch => Recipe {
                partials: &[
                    Partial {
                        from: 1_100.0,
                        to: 700.0,
                        level: 1.0,
                    },
                    Partial {
                        from: 2_200.0,
                        to: 1_400.0,
                        level: 0.35,
                    },
                ],
                attack_us: 500,
                release_tenths: 5,
                decay_tenths: 4,
                peak: 0.34,
            },
            // A thud: a low partial dropping, with a little body above it.
            Self::SheetThud => Recipe {
                partials: &[
                    Partial {
                        from: 150.0,
                        to: 70.0,
                        level: 1.0,
                    },
                    Partial {
                        from: 300.0,
                        to: 140.0,
                        level: 0.3,
                    },
                ],
                attack_us: 1_000,
                release_tenths: 4,
                decay_tenths: 5,
                peak: 0.55,
            },
            // A chime: a fifth, E5 and B5, ringing out, with a faint octave over the top.
            Self::LaunchChime => Recipe {
                partials: &[
                    Partial {
                        from: 659.25,
                        to: 659.25,
                        level: 1.0,
                    },
                    Partial {
                        from: 987.77,
                        to: 987.77,
                        level: 0.6,
                    },
                    Partial {
                        from: 1_318.5,
                        to: 1_318.5,
                        level: 0.2,
                    },
                ],
                attack_us: 3_000,
                release_tenths: 3,
                decay_tenths: 3,
                peak: 0.4,
            },
        }
    }
}

/// The samples of `cue` at `rate` Hz (clamped to [`MIN_RATE`]`..=`[`MAX_RATE`]), mono.
///
/// The sound is the cue's partials under an envelope that is exactly zero at both ends, so it
/// cannot click; the mean is then taken out under that envelope, so it leaves no DC step; the peak
/// is the recipe's, well under full scale.
pub fn synthesize(cue: UiCue, rate: u32) -> Vec<f32> {
    let rate = rate.clamp(MIN_RATE, MAX_RATE);
    let recipe = cue.recipe();
    let frames = usize::try_from(u64::from(rate) * u64::from(cue.duration_ms()) / 1_000)
        .unwrap_or(1)
        .max(2);
    let edge = envelope_edges(&recipe, rate, frames);
    let body = body_of(&recipe, rate, frames);
    let weight: f32 = edge.iter().sum();
    let mean = body.iter().zip(&edge).map(|(b, e)| b * e).sum::<f32>() / weight;
    let mut samples: Vec<f32> = body
        .iter()
        .zip(&edge)
        .map(|(b, e)| (b - mean) * e)
        .collect();
    let loudest = samples.iter().fold(0.0_f32, |top, s| top.max(s.abs()));
    if loudest > 0.0 {
        let scale = recipe.peak / loudest;
        samples.iter_mut().for_each(|s| *s *= scale);
    }
    samples
}

/// The fade-in times the fade-out of a cue of `frames` samples: zero at the first and the last
/// sample, one between.
fn envelope_edges(recipe: &Recipe, rate: u32, frames: usize) -> Vec<f32> {
    let attack = usize::try_from(u64::from(rate) * u64::from(recipe.attack_us) / 1_000_000)
        .unwrap_or(1)
        .clamp(2, frames / 2);
    let release = (frames * recipe.release_tenths as usize / 10).clamp(2, frames / 2);
    (0..frames)
        .map(|at| {
            let rising = if at < attack {
                raised_cosine(at, attack - 1)
            } else {
                1.0
            };
            let falling = if at + release > frames {
                raised_cosine(frames - 1 - at, release - 1)
            } else {
                1.0
            };
            rising * falling
        })
        .collect()
}

/// `0.0` at step 0 rising smoothly to `1.0` at `last`.
fn raised_cosine(step: usize, last: usize) -> f32 {
    0.5 - 0.5 * (PI * step as f32 / last.max(1) as f32).cos()
}

/// The partials of a cue, summed and decaying, before the envelope's edges.
fn body_of(recipe: &Recipe, rate: u32, frames: usize) -> Vec<f32> {
    let rate = rate as f32;
    let length = frames as f32;
    let time_constant = length * recipe.decay_tenths as f32 / 10.0;
    let mut phases = vec![0.0_f32; recipe.partials.len()];
    (0..frames)
        .map(|at| {
            let along = at as f32 / length;
            let sum: f32 = recipe
                .partials
                .iter()
                .zip(&mut phases)
                .map(|(partial, phase)| {
                    let hz = partial.from + (partial.to - partial.from) * along;
                    *phase = (*phase + TAU * hz / rate) % TAU;
                    partial.level * phase.sin()
                })
                .sum();
            sum * (-(at as f32) / time_constant).exp()
        })
        .collect()
}

/// The four cues' samples, made once at one rate and shared between plays.
#[derive(Debug, Clone)]
pub struct UiSounds {
    rate: u32,
    cues: [Arc<[f32]>; 4],
}

impl UiSounds {
    /// The sounds at `rate` Hz (clamped to [`MIN_RATE`]`..=`[`MAX_RATE`]).
    pub fn new(rate: u32) -> Self {
        let rate = rate.clamp(MIN_RATE, MAX_RATE);
        Self {
            rate,
            cues: UiCue::ALL.map(|cue| synthesize(cue, rate).into()),
        }
    }

    /// The rate the sounds are made at, in Hz.
    pub const fn rate(&self) -> u32 {
        self.rate
    }

    /// The mono samples of `cue`.
    pub fn samples(&self, cue: UiCue) -> &Arc<[f32]> {
        // `ALL` lists the cues in the order `cues` holds them.
        let at = UiCue::ALL.iter().position(|&c| c == cue).unwrap_or(0);
        &self.cues[at]
    }

    /// What the four sounds hold in memory, in bytes.
    pub fn footprint_bytes(&self) -> usize {
        self.cues
            .iter()
            .map(|samples| samples.len() * size_of::<f32>())
            .sum()
    }
}

impl Default for UiSounds {
    fn default() -> Self {
        Self::new(DEFAULT_RATE)
    }
}

#[cfg(test)]
mod tests;
