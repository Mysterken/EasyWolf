//! Character effects (command 290, target 1 "Character"): flash and shake
//! on the hero or a map event, confirmed in Game.exe.
//!
//! The handler sends header bits 0..4 = 1 to: the
//! character is `int_args[2]` resolved (`-2` the hero, `-1`
//! the running map event, `n >= 0` map event `n`; nothing happens when it
//! names none), and header bits 4..12 pick the effect through the jump
//! table (index bytes): `0` flash, `1`
//! shake. Every argument is resolved as a reference.
//!
//! The character's step (the map update for map
//! events, the hero's movement half (0, 1)` for the hero; both
//! before the main event) counts the flash down and moves the shake after
//! the character's movement. The draw tints the character's
//! sprite like the screen tone: a channel offset `o` draws at
//! brightness `255 + o` (at most 255) and, for positive offsets, a second
//! additive pass; [`CharacterEffects::flash_tint`] gives `o`. The shake's
//! offset is added to the character's screen position.
//!
//! Types 7..=16 change the character's settings instead
//! ([`CharacterChange`]); types 2..=6, 17..=19 and 50..=52 are not
//! emulated. The followers (`-7..=-3`) take every type in Game.exe (their
//! slots); the engine has no followers, so nothing happens.

use crate::actor::RouteTarget;
use crate::direction::Direction;

/// A shake of this many half swings or more never ends.
const ENDLESS_SHAKE: i32 = 100_000;
/// Game.exe's factor from a percentage step to the `0..=255` scale.
const CHANNEL_SCALE: f64 = 2.55;
/// The flash's weight is `remaining × 1000 / total`.
const FLASH_WEIGHT_SCALE: i32 = 1000;
/// Flash channels are clamped to `-100..=100` (Game.exe keeps `c + 100`
/// as a byte).
const FLASH_CHANNEL_LIMIT: i32 = 100;

/// Effect type (header bits 4..12) of a command 290 on a character, with
/// its parameters as resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterEffect {
    /// Type 0 "Flash": `[header, frames, character, _, red,
    /// green, blue]`, each channel clamped to `-100..=100`; the tint fades
    /// out over `frames`.
    Flash { color: [i32; 3], frames: i32 },
    /// Type 1 "Shake": `[header, half period, character, _,
    /// x, y, times]`: `times` half swings, each out to `(x, y)` pixels and
    /// back over `2 × half period` frames (`half period` at least 1);
    /// `times >= 100_000` never ends.
    Shake {
        x: i32,
        y: i32,
        times: i32,
        half_period: i32,
    },
}

/// A setting command 290 changes on a character (types 7..=16 through the
/// jump table ). Types 8 and 10..=14 read `int_args[4]`
/// as it is (not as a reference), clamped to `0..=1`; the others resolve
/// their arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterChange {
    /// Type 7: pixel movement (int_args[4],
    /// int_args[5])`, see [`crate::Player::pixel_move`]. The Sample Game's
    /// CE 39 "■Switch Pixel Movement" moves the hero this way.
    PixelMove { x: i32, y: i32 },
    /// Type 8:, animate as if walking while at
    /// rest ([`crate::Player::walking_pose`]). CE 39 sets it on the hero and
    /// the followers while a direction key is held.
    WalkingPose(bool),
    /// Type 9: the facing, numpad 1..=9 but 5 (other
    /// values change nothing).
    Facing(Direction),
    /// Types 10..=14: the route options of
    /// commands 32..=41, on or off: idle animation, walk animation, fixed direction, pass-through, above
    /// characters. CE 39 fixes the hero's direction (type 12).
    Option { option: u8, on: bool },
    /// Type 15: the move speed, clamped to `0..=6`.
    MoveSpeed(u8),
    /// Type 16: the move frequency, clamped to
    /// `0..=6`.
    MoveFrequency(u8),
    /// Not command 290: the party operations "Make Party Transparent" (0)
    /// and "Make Party Opaque" (255) of command 270 set the hero's opacity.
    Opacity(u8),
}

/// A setting command 290 changed on a character, applied by the
/// [`crate::EventRunner`] with the map at hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterChangeRequest {
    pub target: RouteTarget,
    pub change: CharacterChange,
}

/// An effect command 290 gave a character, applied by the
/// [`crate::EventRunner`] before anything steps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterEffectRequest {
    pub target: RouteTarget,
    pub effect: CharacterEffect,
}

/// The flash and shake on one character, as Game.exe keeps them on the
/// character object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterEffects {
    /// Red, green, blue in `-100..=100`.
    flash_color: [i32; 3],
    /// Flash frames left; drawn while above 0.
    flash_remaining: i32,
    /// Frames of the whole flash.
    flash_total: i32,
    /// Pixels out at the top of a swing.
    shake_amplitude: (i32, i32),
    /// Half swings left; its parity picks the side.
    shake_times: i32,
    /// Frames to the top of a swing, at least 1.
    shake_half_period: i32,
    /// Frames left in this swing, from `2 × half period`.
    shake_counter: i32,
    /// Pixels the character is drawn away from its place.
    shake_offset: (i32, i32),
}

impl Default for CharacterEffects {
    /// A new character's effects.
    fn default() -> Self {
        Self {
            flash_color: [-FLASH_CHANNEL_LIMIT; 3],
            flash_remaining: 0,
            flash_total: 1,
            shake_amplitude: (0, 0),
            shake_times: 0,
            shake_half_period: 1,
            shake_counter: 0,
            shake_offset: (0, 0),
        }
    }
}

impl CharacterEffects {
    /// Starts `effect`, replacing the running effect of its kind. A shake's
    /// drawn offset is kept until the next step.
    pub fn apply(&mut self, effect: CharacterEffect) {
        match effect {
            CharacterEffect::Flash { color, frames } => {
                self.flash_color =
                    color.map(|c| c.clamp(-FLASH_CHANNEL_LIMIT, FLASH_CHANNEL_LIMIT));
                self.flash_remaining = frames;
                self.flash_total = frames;
            }
            CharacterEffect::Shake {
                x,
                y,
                times,
                half_period,
            } => {
                self.shake_amplitude = (x, y);
                self.shake_times = times;
                self.shake_half_period = half_period.max(1);
                self.shake_counter = self.shake_half_period.wrapping_mul(2);
            }
        }
    }

    /// Advances one frame: the flash counts down;
    /// the shake's offset is taken from the frames left in the swing, then
    /// the swing counts down, and when it ends the next swing starts on the
    /// other side.
    pub fn tick(&mut self) {
        if self.flash_remaining > 0 {
            self.flash_remaining -= 1;
        }
        self.tick_shake();
    }

    fn tick_shake(&mut self) {
        let times = self.shake_times;
        if times <= 0 {
            self.shake_offset = (0, 0);
            return;
        }
        let (counter, half) = (self.shake_counter, self.shake_half_period.max(1));
        let side = if times & 1 == 1 { 1 } else { -1 };
        // Out to the amplitude over the first half of the swing, back over
        // the second, truncated toward 0.
        let along = |amplitude: i32| {
            let out = if counter >= half {
                let past = counter.wrapping_sub(half);
                amplitude.wrapping_sub(amplitude.wrapping_mul(past) / half)
            } else {
                counter.wrapping_mul(amplitude) / half
            };
            side * out
        };
        self.shake_offset = (along(self.shake_amplitude.0), along(self.shake_amplitude.1));
        self.shake_counter = counter.wrapping_sub(1);
        if self.shake_counter <= 0 {
            // An endless shake alternates between two counts.
            let times = if times >= ENDLESS_SHAKE && times & 1 == 0 {
                times + 2
            } else {
                times
            };
            self.shake_times = times - 1;
            self.shake_counter = half.wrapping_mul(2);
        }
    }

    /// Pixels the character is drawn away from its place, right and down.
    pub fn offset(&self) -> (i32, i32) {
        self.shake_offset
    }

    /// The flash's red, green, blue offsets on the `0..=255` scale this
    /// frame, or `None` when no flash shows: the
    /// weight `remaining × 1000 / total`, each channel `trunc(trunc(c ×
    /// weight / 1000) × 2.55)`, so a full +100 gives 254.
    pub fn flash_tint(&self) -> Option<[i32; 3]> {
        if self.flash_remaining <= 0 {
            return None;
        }
        let weight =
            self.flash_remaining.wrapping_mul(FLASH_WEIGHT_SCALE) / self.flash_total.max(1);
        Some(self.flash_color.map(|c| {
            let share = c.wrapping_mul(weight) / FLASH_WEIGHT_SCALE;
            truncate(f64::from(share) * CHANNEL_SCALE)
        }))
    }

    /// True when the character is drawn as it is.
    pub fn is_idle(&self) -> bool {
        self.flash_remaining <= 0 && self.shake_times <= 0 && self.shake_offset == (0, 0)
    }
}

/// `value` truncated toward 0; flash offsets stay within ±255.
fn truncate(value: f64) -> i32 {
    #[allow(clippy::cast_possible_truncation)]
    let value = value.trunc() as i32;
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn flashes_fade_out_over_their_frames() {
        // SampleMapA event 14 "Effect Lady" line 4: `[1, 40, -1, 0, 100,
        // 100, 100]`, a 40-frame flash of +100 on every channel.
        let mut effects = CharacterEffects::default();
        assert_eq!(effects.flash_tint(), None);
        effects.apply(CharacterEffect::Flash {
            color: [100; 3],
            frames: 40,
        });
        // The command's own frame draws at full weight; 2.55 × 100 is just
        // below 255 in double precision.
        assert_eq!(effects.flash_tint(), Some([254; 3]));
        effects.tick();
        // 39 × 1000 / 40 = 975; 100 × 975 / 1000 = 97; 97 × 2.55 = 247.35.
        assert_eq!(effects.flash_tint(), Some([247; 3]));
        let mut drawn = 2;
        while effects.flash_tint().is_some() {
            effects.tick();
            drawn += 1;
        }
        assert_eq!(drawn, 41, "40 frames drawn, the 41st plain");
        assert!(effects.is_idle());
    }

    #[test]
    fn flash_channels_are_clamped_and_signed() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Flash {
            color: [-300, 50, 101],
            frames: 3,
        });
        // -100 × 2.55 = -254.99..., truncated toward 0.
        assert_eq!(effects.flash_tint(), Some([-254, 127, 254]));
        effects.tick();
        // 2 × 1000 / 3 = 666: -66, 33, 66.
        assert_eq!(effects.flash_tint(), Some([-168, 84, 168]));
        // Zero or negative frames draw nothing.
        effects.apply(CharacterEffect::Flash {
            color: [100; 3],
            frames: 0,
        });
        assert_eq!(effects.flash_tint(), None);
        effects.apply(CharacterEffect::Flash {
            color: [100; 3],
            frames: -5,
        });
        effects.tick();
        assert_eq!(effects.flash_tint(), None);
    }

    /// Offsets after each of `ticks` steps.
    fn offsets(effects: &mut CharacterEffects, ticks: usize) -> Vec<(i32, i32)> {
        (0..ticks)
            .map(|_| {
                effects.tick();
                effects.offset()
            })
            .collect()
    }

    #[test]
    fn shakes_swing_out_and_back_alternating_sides() {
        // SampleMapA event 14 line 7: `[17, 1, -1, 0, 2, 0, 100]`, 2 pixels
        // right and left, 100 half swings of 2 frames.
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Shake {
            x: 2,
            y: 0,
            times: 100,
            half_period: 1,
        });
        assert_eq!(effects.offset(), (0, 0));
        let seen = offsets(&mut effects, 201);
        // An even count swings left first.
        assert_eq!(seen[..4], [(0, 0), (-2, 0), (0, 0), (2, 0)]);
        assert_eq!(seen[198..], [(0, 0), (2, 0), (0, 0)], "the last swing");
        assert!(effects.is_idle());
        // A longer half period ramps: 6 frames out to 3 and back.
        effects.apply(CharacterEffect::Shake {
            x: 3,
            y: -6,
            times: 1,
            half_period: 3,
        });
        assert_eq!(
            offsets(&mut effects, 7),
            [(0, 0), (1, -2), (2, -4), (3, -6), (2, -4), (1, -2), (0, 0)]
        );
    }

    #[test]
    fn shake_half_periods_are_at_least_one_and_endless_shakes_last() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Shake {
            x: 4,
            y: 0,
            times: 1,
            half_period: -3,
        });
        assert_eq!(offsets(&mut effects, 3), [(0, 0), (4, 0), (0, 0)]);
        effects.apply(CharacterEffect::Shake {
            x: 4,
            y: 0,
            times: ENDLESS_SHAKE,
            half_period: 1,
        });
        let seen = offsets(&mut effects, 10_000);
        assert_eq!(seen[9_996..], [(0, 0), (-4, 0), (0, 0), (4, 0)]);
        assert!(effects.shake_times >= ENDLESS_SHAKE - 1);
    }
}
