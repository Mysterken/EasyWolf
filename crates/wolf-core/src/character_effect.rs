//! Character effects (command 290, target 1 "Character"): flash and shake
//! on the hero or a map event, confirmed in Game.exe.
//!
//! The handler sends header bits 0..4 = 1 to the character effect: the
//! character is `int_args[2]` resolved as command 201 does (`-2` the hero, `-1`
//! the running map event, `n >= 0` map event `n`; nothing happens when it
//! names none), and header bits 4..12 pick the effect through the jump
//! table: `0` flash, `1`
//! shake. Every argument is resolved as a reference.
//!
//! The character's step (the map update for map
//! events, the hero's movement half for the hero; both
//! before the main event) counts the flash down and moves the shake after
//! the character's movement. The draw tints the character's
//! sprite like the screen tone: a channel offset `o` draws at
//! brightness `255 + o` (at most 255) and, for positive offsets, a second
//! additive pass; [`CharacterEffects::flash_tint`] gives `o`. The shake's
//! offset is added to the character's screen position.
//!
//! Types 2 and 3 are the character twins of the picture blinks (Blink A and
//! Blink B): the setter keeps the colour, the interval and a phase,
//! the step advances the phase, and the draw adds the blink's
//! offset to the flash's. Types 7..=16 change the character's settings
//! instead ([`CharacterChange`]); type 4 is an opacity offset
//! ([`CharacterEffect::Opacity`]); type 52 attaches a picture to the character
//! ([`crate::picture::PictureAttachments`]); type 51 draws extra character sheets over the base
//! one ([`CharacterChange::OverlayLayer`]); types 5, 6 and 17..=49 are not emulated.
//! The followers (`-7..=-3`) take every type in Game.exe (their slots).

use crate::actor::RouteTarget;
use crate::direction::Direction;

/// The sheet name of command 290 type 51 that takes every overlay sheet off a character.
pub const CLEAR_OVERLAYS: &str = "<CLEAR>";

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
    Flash {
        /// Per-channel tint (red, green, blue), each in `-100..=100`.
        color: [i32; 3],
        /// Frames the tint fades out over.
        frames: i32,
    },
    /// Type 4 "Opacity": `[header, frames, character, _, offset]`: an offset
    /// added to the character's opacity, eased from the one shown now to
    /// `offset` over `frames`; `-255` hides the character and `0` shows it as
    /// it is. Not clamped when set; the draw clamps the sum to `0..=255`.
    /// Confirmed in Game.exe (setter, draw and step paths).
    Opacity {
        /// The offset eased to.
        offset: i32,
        /// Frames the change takes.
        frames: i32,
    },
    /// Type 1 "Shake": `[header, half period, character, _,
    /// x, y, times]`: `times` half swings, each out to `(x, y)` pixels and
    /// back over `2 × half period` frames (`half period` at least 1);
    /// `times >= 100_000` never ends.
    Shake {
        /// Horizontal swing amplitude in pixels.
        x: i32,
        /// Vertical swing amplitude in pixels.
        y: i32,
        /// Number of half swings; `100_000` or more never ends.
        times: i32,
        /// Frames per half swing (at least 1).
        half_period: i32,
    },
    /// Types 2 "Blink A" and 3 "Blink B": `[header,
    /// interval, character, _, red, green, blue]`, each channel clamped to
    /// `-100..=100`. The tint swings between the colour and none every
    /// `interval` frames (A there and back over `2 × interval`, B one fade
    /// per `interval`); an `interval` of 0 turns the blink off. Unlike the
    /// pictures' blink, the interval is not halved and the colour is not
    /// scaled.
    Blink {
        /// Per-channel tint (red, green, blue), each in `-100..=100`.
        color: [i32; 3],
        /// Frames between tint swings; 0 turns the blink off.
        interval: i32,
        /// Whether the blink restarts by itself after each cycle.
        auto_flash: bool,
    },
}

/// A setting command 290 changes on a character (types 7..=16 through the
/// jump table). Types 8 and 10..=14 read `int_args[4]`
/// as it is (not as a reference), clamped to `0..=1`; the others resolve
/// their arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterChange {
    /// Type 7: pixel movement by `(int_args[4],
    /// int_args[5])`, see [`crate::Player::pixel_move`]. The Sample Game's
    /// CE 39 "■Switch Pixel Movement" moves the hero this way.
    PixelMove {
        /// Horizontal movement in pixels.
        x: i32,
        /// Vertical movement in pixels.
        y: i32,
    },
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
    Option {
        /// The option bit, one of the `crate::actor` option masks.
        option: u8,
        /// Whether the option is switched on or off.
        on: bool,
    },
    /// Type 15: the move speed, clamped to `0..=6`.
    MoveSpeed(u8),
    /// Type 16: the move frequency, clamped to
    /// `0..=6`.
    MoveFrequency(u8),
    /// Not command 290: the party operations "Make Party Transparent" (0)
    /// and "Make Party Opaque" (255) of command 270
    /// set the hero's opacity.
    Opacity(u8),
    /// Not command 290: the party operation "Warp All Followers to Leader"
    /// (4, 2) of command 270 puts the followers on the
    /// hero's position, at rest (CE 39), see
    /// [`crate::Player::warp_followers_to_leader`].
    WarpFollowers,
    /// Not command 290: the party operations "Party Synchro ON / OFF" (3, 4)
    /// of command 270: while on, the followers step
    /// with the hero in the hero's direction instead of trailing it.
    PartySynchro(bool),
    /// Not command 290: the party operations "Following ON / OFF" (9, 10)
    /// of command 270: while off, the followers stay
    /// where they are when the hero walks.
    PartyFollowing(bool),
    /// Type 50: the character sheet, `str_args[0]` with its
    /// value codes expanded; an empty name clears the sheet.
    /// On the hero it is the party leader's sprite.
    Graphic(String),
    /// Type 51 with a layer slot other than 0: the character sheet `path` (value codes
    /// expanded) drawn over the base sheet in layer `slot`, replacing what the slot held; an
    /// empty `path` takes the slot's sheet off. Slot 0 is the base sheet and arrives as
    /// [`Self::Graphic`] instead.
    OverlayLayer {
        /// The layer slot, not 0.
        slot: i32,
        /// The sheet to draw, `""` to clear the slot.
        path: String,
    },
    /// Type 51 with the sheet name `<CLEAR>` ([`CLEAR_OVERLAYS`]): every overlay sheet comes
    /// off the character, the base sheet stays.
    ClearOverlays,
    /// The types Game.exe takes and leaves out (5, 6, 17..=49 and
    /// anything past 52 return at once, or reach a handler the engine
    /// does not model): the command is valid and changes nothing.
    NoOp,
}

/// A setting command 290 changed on a character, applied by the
/// [`crate::EventRunner`] with the map at hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterChangeRequest {
    /// The character the change applies to.
    pub target: RouteTarget,
    /// The setting to change.
    pub change: CharacterChange,
}

/// An effect command 290 gave a character, applied by the
/// [`crate::EventRunner`] before anything steps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterEffectRequest {
    /// The character the effect applies to.
    pub target: RouteTarget,
    /// The effect to start.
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
    /// Blink colour, red, green, blue in `-100..=100`.
    blink_color: [i32; 3],
    /// Frames of a blink step, 0 or less for none.
    blink_interval: i32,
    /// Frames into the blink's cycle.
    blink_phase: i32,
    /// Blink B fades once per interval; A (0) goes there
    /// and back.
    blink_auto_flash: bool,
    /// Type 4: the offset eased to, the one eased from, and the frames left
    /// and in all.
    opacity_to: i32,
    opacity_from: i32,
    opacity_remaining: i32,
    opacity_total: i32,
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
            blink_color: [0; 3],
            blink_interval: 0,
            blink_phase: 0,
            blink_auto_flash: false,
            opacity_to: 0,
            opacity_from: 0,
            opacity_remaining: 0,
            opacity_total: 0,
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
            CharacterEffect::Opacity { offset, frames } => {
                // The offset reached so far is where the new change starts.
                self.opacity_from = self.opacity_offset();
                self.opacity_to = offset;
                self.opacity_remaining = frames;
                self.opacity_total = frames;
            }
            CharacterEffect::Blink {
                color,
                interval,
                auto_flash,
            } => {
                self.blink_color =
                    color.map(|c| c.clamp(-FLASH_CHANNEL_LIMIT, FLASH_CHANNEL_LIMIT));
                self.blink_interval = interval;
                self.blink_phase = 0;
                self.blink_auto_flash = auto_flash;
            }
        }
    }

    /// Advances one frame: the flash counts down;
    /// the shake's offset is taken from the frames left in the swing, then
    /// the swing counts down, and when it ends the next swing starts on the
    /// other side.
    pub fn tick(&mut self) {
        if self.flash_remaining > 0 {
            self.flash_remaining = self.flash_remaining.saturating_sub(1);
        }
        if self.opacity_remaining > 0 {
            self.opacity_remaining = self.opacity_remaining.saturating_sub(1);
        }
        self.tick_shake();
        self.tick_blink();
    }

    /// The offset the draw adds to the character's opacity (type 4):
    /// `to - (to - from) × remaining / max(total, 1)`.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the divisor is `opacity_total.max(1)`, at least 1"
    )]
    pub fn opacity_offset(&self) -> i32 {
        let span = self.opacity_to.wrapping_sub(self.opacity_from);
        self.opacity_to.wrapping_sub(
            span.wrapping_mul(self.opacity_remaining.max(0)) / self.opacity_total.max(1),
        )
    }

    /// The blink's phase (the character step): one more frame into a cycle of `2 ×
    /// interval` (Blink A) or `interval` (Blink B) frames.
    fn tick_blink(&mut self) {
        if self.blink_interval > 0 {
            let cycle = if self.blink_auto_flash {
                self.blink_interval
            } else {
                self.blink_interval.saturating_mul(2)
            };
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "`blink_interval > 0` was checked above, so `cycle` is at least 1"
            )]
            {
                self.blink_phase = self.blink_phase.wrapping_add(1) % cycle;
            }
        }
    }

    fn tick_shake(&mut self) {
        let times = self.shake_times;
        if times <= 0 {
            self.shake_offset = (0, 0);
            return;
        }
        let (counter, half) = (self.shake_counter, self.shake_half_period.max(1));
        let side: i32 = if times & 1 == 1 { 1 } else { -1 };
        // Out to the amplitude over the first half of the swing, back over
        // the second, truncated toward 0.
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`half` is at least 1, so the divisions cannot divide by zero or overflow"
        )]
        let along = |amplitude: i32| {
            let out = if counter >= half {
                let past = counter.wrapping_sub(half);
                amplitude.wrapping_sub(amplitude.wrapping_mul(past) / half)
            } else {
                counter.wrapping_mul(amplitude) / half
            };
            side.wrapping_mul(out)
        };
        self.shake_offset = (along(self.shake_amplitude.0), along(self.shake_amplitude.1));
        self.shake_counter = counter.wrapping_sub(1);
        if self.shake_counter <= 0 {
            // An endless shake alternates between two counts.
            let times = if times >= ENDLESS_SHAKE && times & 1 == 0 {
                times.wrapping_add(2)
            } else {
                times
            };
            self.shake_times = times.wrapping_sub(1);
            self.shake_counter = half.wrapping_mul(2);
        }
    }

    /// Pixels the character is drawn away from its place, right and down.
    pub fn offset(&self) -> (i32, i32) {
        self.shake_offset
    }

    /// The tint's red, green, blue offsets on the `0..=255` scale this
    /// frame, or `None` when neither the flash nor the blink shows.
    /// The flash weighs `remaining × 1000 / total`
    /// per mille and the blink `|phase - interval| × 1000 / interval` (A) or
    /// `(interval - phase) × 1000 / interval` (B); each channel is `trunc(
    /// trunc(c × blink / 1000) × 2.55 + trunc(trunc(f × flash / 1000) ×
    /// 2.55))`, so a full +100 flash gives 254.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the divisor is `flash_total.max(1)`, at least 1"
    )]
    pub fn flash_tint(&self) -> Option<[i32; 3]> {
        let blinking = self.blink_interval > 0;
        if self.flash_remaining <= 0 && !blinking {
            return None;
        }
        let flash_weight =
            self.flash_remaining.wrapping_mul(FLASH_WEIGHT_SCALE) / self.flash_total.max(1);
        let blink_weight = self.blink_weight();
        let mut tint = [0; 3];
        for (out, (flash, blink)) in tint
            .iter_mut()
            .zip(self.flash_color.into_iter().zip(self.blink_color))
        {
            let flash_offset = truncate(
                f64::from(flash.wrapping_mul(flash_weight) / FLASH_WEIGHT_SCALE) * CHANNEL_SCALE,
            );
            let blink_share = blink.wrapping_mul(blink_weight) / FLASH_WEIGHT_SCALE;
            *out = truncate(f64::from(blink_share) * CHANNEL_SCALE + f64::from(flash_offset));
        }
        Some(tint)
    }

    /// The blink's share of its colour, per mille; 0 when it is off.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the divisor is `interval.max(1)`, at least 1"
    )]
    fn blink_weight(&self) -> i32 {
        if self.blink_interval <= 0 {
            return 0;
        }
        let interval = self.blink_interval;
        let from_dark = if self.blink_auto_flash {
            interval.wrapping_sub(self.blink_phase)
        } else {
            self.blink_phase.wrapping_sub(interval).wrapping_abs()
        };
        from_dark.wrapping_mul(FLASH_WEIGHT_SCALE) / interval.max(1)
    }

    /// True when the character is drawn as it is.
    pub fn is_idle(&self) -> bool {
        self.flash_remaining <= 0
            && self.opacity_offset() == 0
            && self.opacity_remaining <= 0
            && self.blink_interval <= 0
            && self.shake_times <= 0
            && self.shake_offset == (0, 0)
    }
}

/// `value` truncated toward 0; flash offsets stay within ±255.
fn truncate(value: f64) -> i32 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0, which is the intended truncation"
    )]
    let value = value.trunc() as i32;
    value
}

crate::savestate::codec::persist_struct!(CharacterEffects {
    flash_color,
    flash_remaining,
    flash_total,
    shake_amplitude,
    shake_times,
    shake_half_period,
    shake_counter,
    shake_offset,
    blink_color,
    blink_interval,
    blink_phase,
    blink_auto_flash,
    opacity_to,
    opacity_from,
    opacity_remaining,
    opacity_total
});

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

    /// Red channel of the tint after the command's frame and each of
    /// `ticks` steps.
    fn reds(effects: &mut CharacterEffects, ticks: usize) -> Vec<Option<i32>> {
        let mut seen = vec![effects.flash_tint().map(|tint| tint[0])];
        for _ in 0..ticks {
            effects.tick();
            seen.push(effects.flash_tint().map(|tint| tint[0]));
        }
        seen
    }

    #[test]
    fn a_rearmed_blink_a_draws_at_phase_one() {
        // The UTF-8 3.x game map 151 event 4 "hero shade": `290 [33, 5, -2, 0, -40, -40,
        // -35]` runs in a parallel event every frame, the setter resets the
        // phase to 0, the hero's step makes it 1 and the draw follows.
        let mut effects = CharacterEffects::default();
        for _ in 0..3 {
            effects.apply(CharacterEffect::Blink {
                color: [-40, -40, -35],
                interval: 5,
                auto_flash: false,
            });
            effects.tick();
            // |1 - 5| x 1000 / 5 = 800: trunc(trunc(-40 x 800 / 1000) x 2.55).
            assert_eq!(effects.flash_tint(), Some([-81, -81, -71]));
        }
        assert!(!effects.is_idle());
    }

    #[test]
    fn a_blink_of_interval_zero_stops_the_blink() {
        // `290 [49, 0, -2, 0, -30, -30, -25]`, Blink B with interval 0.
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Blink {
            color: [-40, -40, -35],
            interval: 5,
            auto_flash: false,
        });
        assert!(effects.flash_tint().is_some());
        effects.apply(CharacterEffect::Blink {
            color: [-30, -30, -25],
            interval: 0,
            auto_flash: true,
        });
        effects.tick();
        assert_eq!(effects.flash_tint(), None);
        assert!(effects.is_idle());
        // A negative interval never runs either.
        effects.apply(CharacterEffect::Blink {
            color: [-30; 3],
            interval: -4,
            auto_flash: false,
        });
        effects.tick();
        assert_eq!(effects.flash_tint(), None);
    }

    #[test]
    fn blink_a_goes_there_and_back_over_twice_its_interval() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Blink {
            color: [-50, 0, 0],
            interval: 2,
            auto_flash: false,
        });
        // Share |phase - 2| x 1000 / 2 over phases 0, 1, 2, 3, then 0 again.
        assert_eq!(
            reds(&mut effects, 5),
            [-127, -63, 0, -63, -127, -63].map(Some)
        );
    }

    #[test]
    fn blink_b_fades_once_per_interval() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Blink {
            color: [-50, 0, 0],
            interval: 3,
            auto_flash: true,
        });
        // Share (3 - phase) x 1000 / 3 over phases 0, 1, 2, then 0 again.
        assert_eq!(reds(&mut effects, 4), [-127, -84, -40, -127, -84].map(Some));
    }

    #[test]
    fn blink_channels_are_clamped_and_add_to_the_flash() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Blink {
            color: [-500, 0, 0],
            interval: 1,
            auto_flash: true,
        });
        // Clamped to -100: trunc(-100 x 2.55) = -254.
        assert_eq!(effects.flash_tint(), Some([-254, 0, 0]));
        // The flash's truncated offset (254) joins the blink's exact one
        // before the final truncation: trunc(-127.5 + 254) = 126.
        effects.apply(CharacterEffect::Blink {
            color: [-50, 0, 0],
            interval: 2,
            auto_flash: false,
        });
        effects.apply(CharacterEffect::Flash {
            color: [100, 0, 0],
            frames: 40,
        });
        assert_eq!(effects.flash_tint(), Some([126, 0, 0]));
    }

    #[test]
    fn a_flash_alone_is_unchanged_by_a_stopped_blink() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Flash {
            color: [100; 3],
            frames: 40,
        });
        effects.apply(CharacterEffect::Blink {
            color: [-40; 3],
            interval: 0,
            auto_flash: false,
        });
        assert_eq!(effects.flash_tint(), Some([254; 3]));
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
    fn extreme_shake_values_wrap_instead_of_overflowing() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Shake {
            x: i32::MIN,
            y: 0,
            times: 2,
            half_period: 1,
        });
        effects.tick();
        effects.tick();
        // The swing at the full amplitude, flipped to the left side, wraps.
        assert_eq!(effects.offset(), (i32::MIN, 0));
        // An endless count at the top of `i32` wraps when it flips sides.
        effects.apply(CharacterEffect::Shake {
            x: 1,
            y: 1,
            times: i32::MAX - 1,
            half_period: 1,
        });
        for _ in 0..4 {
            effects.tick();
        }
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
    fn a_shake_ramps_up_then_down_with_truncated_divisions() {
        // `t >= D` gives `a - a × (t - D) / D`, `t < D` gives `t × a
        // / D`, from `t = 2 × D`; an odd count swings to the right.
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Shake {
            x: 5,
            y: -5,
            times: 1,
            half_period: 4,
        });
        assert_eq!(
            offsets(&mut effects, 9),
            [
                (0, 0),
                (2, -2),
                (3, -3),
                (4, -4),
                (5, -5),
                (3, -3),
                (2, -2),
                (1, -1),
                (0, 0)
            ]
        );
    }

    #[test]
    fn an_endless_shake_alternates_its_side_without_running_out() {
        let mut effects = CharacterEffects::default();
        effects.apply(CharacterEffect::Shake {
            x: 4,
            y: 0,
            times: ENDLESS_SHAKE + 1,
            half_period: 1,
        });
        // Each swing is two frames: 0, then the top; the side alternates.
        let seen = offsets(&mut effects, 8);
        assert_eq!(
            seen,
            [
                (0, 0),
                (4, 0),
                (0, 0),
                (-4, 0),
                (0, 0),
                (4, 0),
                (0, 0),
                (-4, 0)
            ]
        );
        assert!(effects.shake_times >= ENDLESS_SHAKE);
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

    #[test]
    fn the_opacity_offset_eases_from_where_it_is_to_the_target() {
        // Confirmed in Game.exe: `to - (to - from) × remaining / total`, the count dropping once a step.
        let mut effects = CharacterEffects::default();
        assert_eq!(effects.opacity_offset(), 0);
        effects.apply(CharacterEffect::Opacity {
            offset: -255,
            frames: 0,
        });
        assert_eq!(effects.opacity_offset(), -255, "no frames: at once");
        effects.apply(CharacterEffect::Opacity {
            offset: 0,
            frames: 50,
        });
        assert_eq!(effects.opacity_offset(), -255);
        for _ in 0..25 {
            effects.tick();
        }
        assert_eq!(effects.opacity_offset(), -127);
        // A change in the middle starts from the value reached.
        effects.apply(CharacterEffect::Opacity {
            offset: -255,
            frames: 10,
        });
        assert_eq!(effects.opacity_offset(), -127);
        for _ in 0..10 {
            effects.tick();
        }
        assert_eq!(effects.opacity_offset(), -255);
        assert!(!effects.is_idle(), "a hidden character keeps its effect");
    }
}
